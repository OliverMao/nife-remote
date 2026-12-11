// 端口转发窗口的参数：桌面版由 Rust 注入 `window.__NIFE_PORTS__`（见 src-tauri/src/viewer.rs），
// 网页版从 `?ports=<JSON>` 读。没有就是普通窗口（管理界面或远程窗口）。
export interface PortsTarget {
  /** 控制码（6 位数字） */
  code: string;
  /** 被控端的名字（还没连上时先显示它） */
  name: string;
}

declare global {
  interface Window {
    __NIFE_PORTS__?: { code?: unknown; name?: unknown };
  }
}

const str = (v: unknown) => (typeof v === "string" ? v : "");

/** 这个窗口是不是端口转发窗口 */
export function portsTarget(): PortsTarget | null {
  const injected = window.__NIFE_PORTS__;
  if (injected) {
    const code = str(injected.code);
    if (/^\d{6}$/.test(code)) return { code, name: str(injected.name) };
  }
  const raw = new URLSearchParams(location.search).get("ports");
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw) as { code?: unknown; name?: unknown };
    const code = str(parsed.code);
    if (/^\d{6}$/.test(code)) return { code, name: str(parsed.name) };
  } catch {
    /* 不是端口转发窗口 */
  }
  return null;
}
