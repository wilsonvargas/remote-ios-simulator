//! Reads the apps that will be installed in a simulator.

use std::{
    fs,
    io::{self, Write},
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use flate2::{Compression, write::GzEncoder};
use tar::{Builder, EntryType, Header};

/// What the agent can open.
pub const ARCHIVES: [&str; 5] = ["zip", "ipa", "tar", "gz", "tgz"];

/// The name to show for the app in this file or folder.
pub fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

/// Returns an archive with the app, which is the file itself if it already is one.
pub fn read(path: &Path) -> Result<Vec<u8>> {
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    let extension = extension.to_lowercase();
    if !path.is_dir() {
        ensure!(
            ARCHIVES.contains(&&*extension),
            "{} is not an app. It has to be an .app folder, or a .zip, .tar.gz or .ipa file with one",
            name(path)
        );
        return fs::read(path).with_context(|| format!("could not read {}", path.display()));
    }
    ensure!(
        extension == "app",
        "{} is not an app. The name of the folder has to end in .app",
        name(path)
    );
    pack(path).with_context(|| format!("could not read {}", path.display()))
}

fn pack(app: &Path) -> Result<Vec<u8>> {
    // The network is usually fast, so it is not worth compressing more.
    let mut archive = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    add(&mut archive, app, &name(app))?;
    Ok(archive.into_inner()?.finish()?)
}

/// Adds a file or a folder with everything in it.
fn add(archive: &mut Builder<impl Write>, path: &Path, name: &str) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    let mut header = Header::new_gnu();
    // Windows does not know which files are programs.
    header.set_mode(0o755);
    if metadata.is_symlink() {
        header.set_entry_type(EntryType::Symlink);
        header.set_size(0);
        archive.append_link(&mut header, name, fs::read_link(path)?)?;
    } else if metadata.is_dir() {
        header.set_entry_type(EntryType::Directory);
        header.set_size(0);
        archive.append_data(&mut header, format!("{name}/"), io::empty())?;
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let Some(file) = entry.file_name().to_str().map(str::to_owned) else {
                bail!("{} is not valid Unicode", entry.path().display());
            };
            add(archive, &entry.path(), &format!("{name}/{file}"))?;
        }
    } else {
        let file = fs::File::open(path)?;
        header.set_size(metadata.len());
        archive.append_data(&mut header, name, file)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::GzDecoder;
    use std::{collections::BTreeMap, io::Read};

    #[test]
    fn a_folder_becomes_an_archive_with_programs() {
        let folder = std::env::temp_dir().join(format!("rsim-pack-{}", std::process::id()));
        let app = folder.join("Mi año.app");
        // Longer than what the oldest format of these archives allows.
        let long = "x".repeat(120);
        fs::create_dir_all(app.join("Frameworks")).unwrap();
        fs::write(app.join("Info.plist"), "info").unwrap();
        fs::write(app.join("Frameworks").join(&long), "library").unwrap();
        let archive = read(&app).unwrap();

        let mut files = BTreeMap::new();
        for entry in tar::Archive::new(GzDecoder::new(&archive[..]))
            .entries()
            .unwrap()
        {
            let mut entry = entry.unwrap();
            assert_eq!(entry.header().mode().unwrap(), 0o755);
            let mut contents = String::new();
            entry.read_to_string(&mut contents).unwrap();
            let path = entry.path().unwrap().to_str().unwrap().replace('\\', "/");
            files.insert(path.trim_end_matches('/').to_owned(), contents);
        }
        let expected = [
            ("Mi año.app".to_owned(), ""),
            ("Mi año.app/Frameworks".to_owned(), ""),
            (format!("Mi año.app/Frameworks/{long}"), "library"),
            ("Mi año.app/Info.plist".to_owned(), "info"),
        ];
        assert_eq!(
            files,
            expected.map(|(name, text)| (name, text.to_owned())).into()
        );

        fs::write(folder.join("app.zip"), "zip").unwrap();
        assert_eq!(read(&folder.join("app.zip")).unwrap(), b"zip");
        fs::write(folder.join("app.exe"), "exe").unwrap();
        for other in [&folder, &folder.join("app.exe")] {
            assert!(format!("{:#}", read(other).unwrap_err()).contains("is not an app"));
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
