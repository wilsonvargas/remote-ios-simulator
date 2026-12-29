//! The files of a project on this computer, and what the Mac has to receive.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::{Context, Result, ensure};
use flate2::{Compression, write::GzEncoder};
use ignore::WalkBuilder;
use rsim_protocol::project::Files;
use sha2::{Digest, Sha256};
use tar::{Builder, Header};

/// Says what not to send, like a `.gitignore`.
const IGNORE_FILE: &str = ".rsimignore";
/// More than this is probably not the source of an app.
const MAX_SIZE: u64 = 500 * 1024 * 1024;

/// What shows that a file may have changed, without reading it.
type Look = (u64, Option<SystemTime>);

pub struct Source {
    root: PathBuf,
    ignored: Vec<&'static str>,
    /// The contents that were already read.
    known: HashMap<String, (Look, String)>,
}

impl Source {
    /// The files in `root`, without the ones with these names nor what is inside of them.
    pub fn new(root: PathBuf, ignored: Vec<&'static str>) -> Self {
        Self {
            root,
            ignored,
            known: HashMap::new(),
        }
    }

    fn look(&self) -> Result<BTreeMap<String, Look>> {
        let ignored = self.ignored.clone();
        let walk = WalkBuilder::new(&self.root)
            .standard_filters(false)
            .add_custom_ignore_filename(IGNORE_FILE)
            .filter_entry(move |entry| {
                let name = entry.file_name();
                entry.depth() == 0 || !ignored.iter().any(|ignored| name == *ignored)
            })
            .build();
        let mut found = BTreeMap::new();
        let mut size = 0;
        for entry in walk {
            // They can disappear meanwhile, as when an editor saves.
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let path = entry.path().strip_prefix(&self.root)?;
            let path = path
                .to_str()
                .with_context(|| format!("{} is not valid Unicode", path.display()))?;
            let path = if cfg!(windows) {
                path.replace('\\', "/")
            } else {
                path.to_owned()
            };
            size += metadata.len();
            ensure!(
                size <= MAX_SIZE,
                "{} has more than {} MB. Say what not to send in a {IGNORE_FILE} file, which is \
                 written like a .gitignore, or choose a smaller folder with --root",
                self.root.display(),
                MAX_SIZE / 1024 / 1024
            );
            found.insert(path, (metadata.len(), metadata.modified().ok()));
        }
        Ok(found)
    }

    /// The files there are now. Only reads the ones that look different than the last time.
    pub fn files(&mut self) -> Result<Files> {
        let mut known = HashMap::new();
        for (path, look) in self.look()? {
            let content = match self.known.remove(&path) {
                Some((before, content)) if before == look => content,
                _ => match self.read(&path)? {
                    Some((contents, _)) => fingerprint(&contents),
                    None => continue,
                },
            };
            known.insert(path, (look, content));
        }
        self.known = known;
        let files = self.known.iter();
        Ok(files
            .map(|(path, (_, content))| (path.clone(), content.clone()))
            .collect())
    }

    /// The contents of a file and whether it is a program, or `None` if it no longer exists.
    fn read(&self, path: &str) -> Result<Option<(Vec<u8>, bool)>> {
        let file = self.root.join(path);
        let mut contents = match fs::read(&file) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            contents => contents.with_context(|| format!("could not read {}", file.display()))?,
        };
        let is_script = contents.starts_with(b"#!");
        // Git may write them like this on Windows, and then the Mac does not find their shell.
        if is_script && cfg!(windows) {
            contents = String::from_utf8(contents)
                .map(|text| text.replace("\r\n", "\n").into_bytes())
                .unwrap_or_else(|error| error.into_bytes());
        }
        Ok(Some((contents, is_script || is_executable(&file))))
    }

    /// An archive with these files.
    pub fn pack<'a>(&self, paths: impl IntoIterator<Item = &'a String>) -> Result<Vec<u8>> {
        // The network is usually fast, so it is not worth compressing more.
        let mut archive = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for path in paths {
            let Some((contents, is_program)) = self.read(path)? else {
                continue;
            };
            let mut header = Header::new_gnu();
            header.set_mode(if is_program { 0o755 } else { 0o644 });
            header.set_size(contents.len() as u64);
            archive.append_data(&mut header, path, &contents[..])?;
        }
        Ok(archive.into_inner()?.finish()?)
    }
}

/// The paths that `new` adds or changes.
pub fn changed<'a>(old: &Files, new: &'a Files) -> Vec<&'a String> {
    let files = new.iter();
    let changed = files.filter(|(path, content)| old.get(*path) != Some(content));
    changed.map(|(path, _)| path).collect()
}

fn fingerprint(contents: &[u8]) -> String {
    let hash = Sha256::digest(contents);
    hash.iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(unix)]
fn is_executable(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(file).is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
}

/// Windows does not know it.
#[cfg(not(unix))]
fn is_executable(_: &Path) -> bool {
    false
}

/// The name of the copy of this project on the Mac, which is always the same.
pub fn copy_name(root: &Path) -> String {
    let computer = std::env::var("COMPUTERNAME").unwrap_or_default();
    let place = format!("{computer}\n{}", root.display());
    let name = root.file_name().unwrap_or_default().to_string_lossy();
    let name: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(30)
        .collect();
    format!("{name}-{}", &fingerprint(place.as_bytes())[..12])
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::GzDecoder;
    use std::io::Read;

    #[test]
    fn sends_only_what_changed() {
        let root = std::env::temp_dir().join(format!("rsim-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let write = |path: &str, text: &str| {
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        };
        write("lib/main.dart", "one");
        write("lib/build", "a file with that name is not sent either");
        write("build/big", "x");
        write(".env", "kept");
        write(".gitignore", ".env");
        write("tool/run.sh", "#!/bin/sh\r\necho\r\n");
        write("videos/demo.mov", "x");
        write(IGNORE_FILE, "*.mov\n");
        let mut source = Source::new(root.clone(), vec!["build"]);
        let first = source.files().unwrap();
        let paths: Vec<_> = first.keys().map(String::as_str).collect();
        let expected = [
            ".env",
            ".gitignore",
            IGNORE_FILE,
            "lib/main.dart",
            "tool/run.sh",
        ];
        assert_eq!(paths, expected);
        assert_eq!(source.files().unwrap(), first);

        write("lib/main.dart", "three");
        fs::remove_file(root.join(".env")).unwrap();
        let second = source.files().unwrap();
        assert_eq!(changed(&first, &second), ["lib/main.dart"]);
        assert!(!second.contains_key(".env"));

        let archive = source.pack(second.keys()).unwrap();
        let mut archive = tar::Archive::new(GzDecoder::new(&archive[..]));
        let mut sent = BTreeMap::new();
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let mut text = String::new();
            entry.read_to_string(&mut text).unwrap();
            let path = entry.path().unwrap().to_str().unwrap().replace('\\', "/");
            sent.insert(path, (entry.header().mode().unwrap(), text));
        }
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(sent.len(), second.len());
        assert_eq!(sent["lib/main.dart"], (0o644, "three".into()));
        assert_eq!(sent["tool/run.sh"].0, 0o755);
        if cfg!(windows) {
            assert_eq!(sent["tool/run.sh"].1, "#!/bin/sh\necho\n");
        }
    }

    #[test]
    fn the_name_of_the_copy_is_valid_and_does_not_repeat() {
        let one = copy_name(Path::new("/work/Mi año (2)"));
        assert_eq!(one, copy_name(Path::new("/work/Mi año (2)")));
        assert_ne!(one, copy_name(Path::new("/other/Mi año (2)")));
        assert!(one.starts_with("Miao2-"), "{one}");
    }
}
