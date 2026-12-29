import * as vscode from 'vscode';
import type { Bridge } from './bridge';
import { type Mac, describeHost, describeMac, parseMac } from './mac';

interface Item extends vscode.QuickPickItem {
  mac?: Mac;
  host?: string;
  name?: string | null;
  action?: 'search';
}

/**
 * Asks for a Mac: one used before, one on the network, or one that is written.
 *
 * With `search`, it starts to look for them right away.
 */
export async function chooseMac(
  bridge: Bridge,
  recent: Mac[],
  search: boolean,
): Promise<Mac | undefined> {
  const chosen = await pick(bridge, recent, search);
  if (!chosen || chosen.mac) return chosen?.mac;
  const { host, name } = chosen;
  if (!host) return undefined;
  const user = await vscode.window.showInputBox({
    title: `Connect to ${name ? `${name} (${host})` : host}`,
    prompt: 'Your user on that Mac. To see it, run whoami there.',
    value: recent[0]?.user,
    ignoreFocusOut: true,
    validateInput: (text) =>
      text === '' || parseMac(`${text.trim()}@${host}`) ? undefined : 'It is only the user, like ana',
  });
  return user ? parseMac(`${user.trim()}@${host}`) : undefined;
}

function pick(bridge: Bridge, recent: Mac[], search: boolean): Promise<Item | undefined> {
  return new Promise((resolve) => {
    const picker = vscode.window.createQuickPick<Item>();
    picker.title = 'Connect to a Mac';
    picker.placeholder = 'Choose a Mac, or write user@host';
    picker.matchOnDescription = true;
    picker.ignoreFocusOut = true;
    /** The search whose results are shown. */
    let shown: number | undefined;
    /** The result that is chosen without the user having done it. */
    let suggested: string | undefined;

    const update = () => {
      const { scan, error } = bridge.state;
      const failure = shown !== undefined && scan.count === 0 ? error : null;
      const hosts = shown !== undefined && scan.count >= shown ? scan.hosts : [];
      const isSearching = shown !== undefined && !failure && (scan.count < shown || scan.running);
      const items: Item[] = [];
      const section = (label: string) =>
        items.push({ label, kind: vscode.QuickPickItemKind.Separator });

      const written = parseMac(picker.value);
      if (written) {
        items.push({ label: `$(plug) ${describeMac(written)}`, alwaysShow: true, mac: written });
      }
      if (recent.length > 0) section('Recent');
      for (const mac of recent) items.push({ label: `$(history) ${describeMac(mac)}`, mac });
      section('On your network');
      for (const host of hosts) {
        const icon = host.likely_mac ? 'device-desktop' : 'question';
        const label = `$(${icon}) ${describeHost(host)}`;
        items.push({ label, description: host.address, host: host.address, name: host.name });
      }
      items.push({
        label: isSearching
          ? '$(loading~spin) Searching…'
          : shown === undefined
            ? '$(search) Search the network'
            : '$(refresh) Search again',
        detail:
          failure ??
          (shown !== undefined && !isSearching && hosts.length === 0
            ? 'No computers were found. Remote Login has to be on in the Mac, in the same network.'
            : undefined),
        alwaysShow: true,
        action: 'search',
      });

      // Results arrive while the user moves through the list.
      const active = picker.activeItems[0];
      picker.busy = isSearching;
      picker.keepScrollPosition = true;
      picker.items = items;
      // The best result goes first and may arrive last, so it is chosen until the user moves.
      const isWaiting = active?.action || (active?.host && active.host === suggested);
      const first = items.find((item) => item.host);
      if (isWaiting && first) suggested = first.host;
      const same =
        isWaiting && first
          ? first
          : items.find((item) => item.label === active?.label && item.host === active?.host);
      if (same && !written) picker.activeItems = [same];
    };
    const start = () => {
      const { scan } = bridge.state;
      shown = scan.running ? scan.count : scan.count + 1;
      bridge.send('scan');
      update();
    };

    const subscriptions = [
      bridge.onState(update),
      picker.onDidChangeValue(update),
      picker.onDidAccept(() => {
        const [item] = picker.selectedItems;
        if (item?.action === 'search') {
          if (!picker.busy) start();
        } else if (item) {
          resolve(item);
          picker.hide();
        }
      }),
      picker.onDidHide(() => {
        resolve(undefined);
        for (const subscription of subscriptions) subscription.dispose();
        picker.dispose();
      }),
    ];
    if (search) start();
    else update();
    picker.show();
  });
}
