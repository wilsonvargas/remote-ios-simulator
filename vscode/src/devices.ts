import * as vscode from 'vscode';
import type { Bridge } from './bridge';
import type { Device } from './messages';

/** The list of simulators in the side bar. */
export class Devices implements vscode.TreeDataProvider<Device> {
  private readonly changes = new vscode.EventEmitter<void>();
  readonly onDidChangeTreeData = this.changes.event;

  constructor(private readonly bridge: Bridge) {
    bridge.onState(() => this.changes.fire());
  }

  getChildren(parent?: Device): Device[] {
    return parent ? [] : (this.bridge.state.devices ?? []);
  }

  getTreeItem(device: Device): vscode.TreeItem {
    const item = new vscode.TreeItem(device.name);
    item.id = device.udid;
    item.description = device.runtime;
    item.contextValue = device.task ? 'busy' : device.booted ? 'on' : 'off';
    const color = device.booted ? new vscode.ThemeColor('charts.green') : undefined;
    item.iconPath = new vscode.ThemeIcon(device.task ? 'loading~spin' : 'device-mobile', color);
    const doing = { booting: 'Turning on…', shutting_down: 'Turning off…' };
    const status = device.task ? doing[device.task] : device.booted ? 'On' : 'Off';
    item.tooltip = `${device.name} · ${device.runtime}\n${status}`;
    item.accessibilityInformation = { label: `${device.name}, ${device.runtime}, ${status}` };
    item.command = { command: 'remoteSimulator.open', title: 'Open', arguments: [device] };
    return item;
  }
}
