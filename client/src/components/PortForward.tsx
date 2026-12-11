// 端口转发窗口：把本机的一个端口接到对方电脑的 `127.0.0.1:端口` 上。
//
// 转发本身在 Rust 里跑（见 src-tauri/src/ports.rs）：规则、监听、隧道都跟着进程活，
// 所以关掉这个窗口转发不会停；窗口只是它的管理界面。
//
// 走账号服务的隧道（和文件传输同一套），因此两台设备要在同一个账号里、对方在线。
import { useCallback, useEffect, useRef, useState } from "react";
import { api, toProblem, type PortRule } from "../lib/api";
import { setLang, t, useT } from "../lib/i18n";
import { problemText } from "../lib/messages";
import type { PortsTarget } from "../lib/ports-window";

/** 65535 以内的端口号；空字符串当成 0（本机端口 0 = 由系统挑） */
function portOf(value: string): number {
  const n = Number.parseInt(value.replace(/\D/g, ""), 10);
  return Number.isFinite(n) && n > 0 && n <= 65535 ? n : 0;
}

/** 流量：KB / MB / GB */
function bytesOf(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

/** 规则状态的那句话 */
function stateText(rule: PortRule): string {
  return t(`ports.state.${rule.state}` as "ports.state.idle");
}

export function PortForward({ target }: { target: PortsTarget }) {
  useT();
  const [rules, setRules] = useState<PortRule[]>([]);
  const [remote, setRemote] = useState("");
  const [local, setLocal] = useState("");
  /** 出错 / 提示：窗口顶部那一行（不是错误时用中性色，见 styles.css 的 .pf-note） */
  const [problem, setProblem] = useState<string | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const toastTimer = useRef(0);

  // 这个窗口是浅色的（见 styles.css 的 .pf）：页面声明的是深色 color-scheme，改回来滚动条才是浅的
  useEffect(() => {
    document.documentElement.style.colorScheme = "light";
  }, []);

  const fail = useCallback((e: unknown) => {
    // 界面上是翻译过的一句话，DevTools（F12）里留一份原样的，方便对着日志排查
    console.error("port forwarding failed:", e);
    setProblem(problemText(toProblem(e)));
  }, []);

  const say = useCallback((msg: string) => {
    setToast(msg);
    window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 1600);
  }, []);

  useEffect(() => api.onLangChanged(setLang), []);

  useEffect(() => {
    void api.portsList().then(setRules, fail);
    return api.onPortsChanged(setRules);
  }, [fail]);

  const add = () => {
    const to = portOf(remote);
    if (!to) return fail({ kind: "failed", detail: "empty port" });
    void api.portsAdd({ code: target.code, name: target.name, remote: to, local: portOf(local) }).then(
      (rule) => {
        setRemote("");
        setLocal("");
        setProblem(null);
        // 先把它摆上（状态是"正在连接"），不等事件推送：这样点完立刻有反馈
        setRules((list) => [...list.filter((r) => r.id !== rule.id), rule]);
      },
      fail,
    );
  };

  const copy = (rule: PortRule) => {
    void navigator.clipboard.writeText(`127.0.0.1:${rule.local}`).then(
      () => say(t("ports.copied")),
      () => say(`127.0.0.1:${rule.local}`),
    );
  };

  const running = (r: PortRule) => r.state === "listening" || r.state === "starting";
  /** 规则在 Rust 里是全局的：这个窗口只管自己这台设备的 */
  const mine = rules.filter((r) => r.code === target.code);

  return (
    <div className="pf">
      <div className="pf-body">
        {/* 一行说明：这东西是干什么的、什么时候用（其余解释交给下面那行小字） */}
        <div className="pf-head">
          <div>
            <h1 className="pf-title">{t("ports.title")}</h1>
            <p className="pf-sub">{t("ports.subtitle")}</p>
          </div>
          <span className="pf-peer">{target.name || t("devices.unnamed")}</span>
        </div>

        {problem && <div className="pf-problem">{problem}</div>}

        <div className="pf-add">
          <label className="pf-field">
            <span>{t("ports.remote")}</span>
            <input
              inputMode="numeric"
              value={remote}
              placeholder="3389"
              onChange={(e) => setRemote(e.target.value.replace(/\D/g, "").slice(0, 5))}
              onKeyDown={(e) => e.key === "Enter" && add()}
            />
          </label>
          <span className="pf-arrow" aria-hidden>
            ←
          </span>
          <label className="pf-field">
            <span>{t("ports.local")}</span>
            <input
              inputMode="numeric"
              value={local}
              placeholder={t("ports.auto")}
              onChange={(e) => setLocal(e.target.value.replace(/\D/g, "").slice(0, 5))}
              onKeyDown={(e) => e.key === "Enter" && add()}
            />
          </label>
          <button className="pf-primary" onClick={add} disabled={!portOf(remote)}>
            {t("ports.add")}
          </button>
          <span className="spacer" />
          {toast && <span className="pf-toast">{toast}</span>}
        </div>

        <div className="pf-cols">
          <span>{t("ports.remote")}</span>
          <span>{t("ports.address")}</span>
          <span>{t("ports.state")}</span>
          <span>{t("ports.conns")}</span>
          <span>{t("ports.traffic")}</span>
          <span />
        </div>

        <div className="pf-list">
          {mine.map((rule) => (
            <div className={`pf-row ${rule.state}`} key={rule.id}>
              <span className="pf-cell remote">{rule.remote}</span>
              <button className="pf-cell address" title={t("ports.copy")} onClick={() => copy(rule)}>
                127.0.0.1:{rule.local}
              </button>
              <span className="pf-cell state">
                <i className={`pf-dot ${rule.state}`} aria-hidden />
                <span className="pf-state-text">{stateText(rule)}</span>
                {rule.error && (
                  <span className="pf-state-detail" title={rule.error}>
                    {rule.error}
                  </span>
                )}
              </span>
              <span className="pf-cell muted">{running(rule) ? rule.conns : ""}</span>
              <span className="pf-cell muted">
                {running(rule) ? `↑${bytesOf(rule.sent)} ↓${bytesOf(rule.received)}` : ""}
              </span>
              <span className="pf-ops">
                <button
                  className="pf-op"
                  onClick={() =>
                    running(rule) ? void api.portsStop(rule.id).catch(fail) : void api.portsStart(rule.id).catch(fail)
                  }
                >
                  {running(rule) ? t("ports.stop") : t("ports.start")}
                </button>
                <button
                  className="pf-op"
                  title={t("common.delete")}
                  onClick={() => void api.portsRemove(rule.id).catch(fail)}
                >
                  ✕
                </button>
              </span>
            </div>
          ))}

          {mine.length === 0 && (
            <div className="pf-empty">
              <p className="pf-empty-title">{t("ports.empty")}</p>
              <p className="muted small">{t("ports.emptyHint")}</p>
            </div>
          )}
        </div>

        {/* 两句边界：只监听本机、要同一个账号（文案只讲这两种限制，别的不用解释） */}
        <div className="pf-foot muted small">
          <span>{t("ports.onlyLoopback")}</span>
          <span>{t("ports.needAccount")}</span>
        </div>
      </div>
    </div>
  );
}

/** 远程窗口里打开端口转发（见 components/ControlCenter.tsx） */
export function openPortForward(code: string, name: string): Promise<void> {
  return api.openPortsWindow({ code, name });
}
