/**
 * The Web UI and desktop shell share their pages and API.
 * A desktop shell can inject the bridge consumed by DesktopRuntimeAdapter.
 */
export class WebRuntimeAdapter {
  kind = "web";
  capabilities = {
    localFolderSync: false,
    rosBridge: false,
    localSimulator: false,
    localGpuPreprocess: false
  };

  async selectLocalFolder() {
    throw new Error("Directory synchronization requires the desktop runtime");
  }

  async connectRos() {
    throw new Error("The ROS bridge requires the desktop runtime");
  }
}

export class DesktopRuntimeAdapter extends WebRuntimeAdapter {
  kind = "desktop";
  capabilities = {
    localFolderSync: true,
    rosBridge: true,
    localSimulator: true,
    localGpuPreprocess: true
  };

  constructor(bridge = globalThis.openPhysicalAI) {
    super();
    this.bridge = bridge;
  }

  async selectLocalFolder() {
    if (!this.bridge?.selectFolder) throw new Error("The desktop runtime did not provide a selectFolder bridge");
    return this.bridge.selectFolder();
  }

  async connectRos(profile) {
    if (!this.bridge?.connectRos) throw new Error("The desktop runtime did not provide a connectRos bridge");
    return this.bridge.connectRos(profile);
  }
}

export function detectRuntime() {
  return globalThis.openPhysicalAI ? new DesktopRuntimeAdapter() : new WebRuntimeAdapter();
}
