// 扫码登录面板（LoginView 的默认页）：申请票据 → 显示微信小程序码 → 轮询。
//
// 服务端流程见 server/auth/README.md：微信扫小程序码直接打开小程序，用户确认后桌面端轮询拿到登录凭证
// （Rust 端 accounts::qr_poll 已经把它存进 session.json，这里只把账号交给上层切界面）。
import { useCallback, useEffect, useRef, useState } from "react";
import { api, toProblem, type AccountInfo, type Problem, type QrState, type QrTicket } from "../lib/api";
import { useT } from "../lib/i18n";
import { problemText } from "../lib/messages";
import { IconScan, IconWarn } from "./Icons";

type ViewState = QrState | "loading" | "error";

/** 轮询间隔：小程序码被扫 / 确认之后最多一秒多就看到 */
const POLL_EVERY = 1200;

export function LoginQr({ onSignedIn }: { onSignedIn: (account: AccountInfo) => void }) {
  const t = useT();
  const [ticket, setTicket] = useState<QrTicket | null>(null);
  const [image, setImage] = useState("");
  const [state, setState] = useState<ViewState>("loading");
  const [error, setError] = useState<Problem | null>(null);
  const [now, setNow] = useState(() => Date.now());
  // 当前票据（组件卸载 / 刷新时要取消它）；以及用来丢弃过期请求的结果
  const ticketRef = useRef<string | null>(null);
  const generation = useRef(0);

  const start = useCallback(async () => {
    const mine = ++generation.current;
    const old = ticketRef.current;
    ticketRef.current = null;
    if (old) void api.accountQrCancel(old).catch(() => {});
    setTicket(null);
    setState("loading");
    setImage("");
    setError(null);
    try {
      const fresh = await api.accountQrCreate();
      // 生成期间用户又点了刷新 / 组件已经卸载：这张票不要了
      if (mine !== generation.current) {
        void api.accountQrCancel(fresh.ticket).catch(() => {});
        return;
      }
      if (!fresh.image) {
        void api.accountQrCancel(fresh.ticket).catch(() => {});
        throw {
          kind: "account",
          code: fresh.imageError || (fresh.mock ? "wx_mock" : "wx_code_failed"),
        } satisfies Problem;
      }
      ticketRef.current = fresh.ticket;
      setTicket(fresh);
      setImage(fresh.image);
      setState("pending");
      setNow(Date.now());
    } catch (e) {
      if (mine !== generation.current) return;
      setError(toProblem(e));
      setState("error");
    }
  }, []);

  // 打开登录页就申请一张；离开时告诉服务端别等了
  useEffect(() => {
    void start();
    return () => {
      generation.current += 1;
      const current = ticketRef.current;
      ticketRef.current = null;
      if (current) void api.accountQrCancel(current).catch(() => {});
    };
  }, [start]);

  // 轮询：pending / scanned 时继续，confirmed 把账号交给上层，其余状态停下
  useEffect(() => {
    const current = ticket?.ticket;
    if (!current) return;
    let stopped = false;
    let timer: number | undefined;
    const poll = async () => {
      try {
        const reply = await api.accountQrPoll(current);
        if (stopped) return;
        setError(null);
        setState(reply.state);
        if (reply.state === "confirmed") {
          if (reply.account) onSignedIn(reply.account);
          return;
        }
        if (reply.state === "pending" || reply.state === "scanned") {
          timer = window.setTimeout(poll, POLL_EVERY);
        }
      } catch (e) {
        if (stopped) return;
        const problem = toProblem(e);
        // 票据过期清理掉之后服务端回 404：按"过期"处理，不要一直重试
        if (problem.kind === "account" && problem.code === "qr_not_found") {
          setState("expired");
          return;
        }
        setError(problem);
        timer = window.setTimeout(poll, POLL_EVERY * 2);
      }
    };
    timer = window.setTimeout(poll, 600);
    return () => {
      stopped = true;
      if (timer !== undefined) window.clearTimeout(timer);
    };
  }, [ticket?.ticket, onSignedIn]);

  // 过期后自动换一张（用户还在登录页的话；关掉页面会在卸载时取消）
  useEffect(() => {
    if (state !== "expired") return;
    const timer = window.setTimeout(() => void start(), 1500);
    return () => window.clearTimeout(timer);
  }, [state, start]);

  // 倒计时（只影响文案，不参与轮询）
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, []);

  const left = ticket ? Math.max(0, Math.ceil(ticket.expiresAt - now / 1000)) : 0;
  const waiting = state === "pending" || state === "scanned";
  const status =
    state === "loading"
      ? t("login.qr.loading")
      : state === "scanned"
        ? t("login.qr.scanned")
        : state === "confirmed"
          ? t("login.qr.confirmed")
          : state === "expired"
            ? t("login.qr.expired")
            : state === "canceled"
              ? t("login.qr.canceled")
              : state === "error"
                ? t("login.qr.error")
                : t("login.qr.waiting");

  return (
    <div className="login-qr">
      <div className={`login-qr-frame ${state}`} aria-busy={state === "loading"}>
        {image ? (
          <img src={image} width={220} height={220} alt={t("login.qr.alt")} draggable={false} />
        ) : (
          <div className="login-qr-placeholder">
            <IconScan size={34} />
          </div>
        )}
        {state === "scanned" && (
          <div className="login-qr-cover">
            <IconScan size={30} />
          </div>
        )}
      </div>
      <div className={`login-qr-status ${state}`} role="status">
        {status}
      </div>
      {waiting && <div className="login-qr-hint">{t("login.qr.scanHint")}</div>}
      {waiting && left > 0 && <div className="login-qr-ttl">{t("login.qr.left", { n: left })}</div>}
      {(state === "expired" || state === "canceled" || state === "error") && (
        <button className="login-link" type="button" onClick={() => void start()}>
          {t("login.qr.refresh")}
        </button>
      )}
      {error && (
        <div className="error-box left" role="alert">
          <IconWarn size={15} />
          <span>{problemText(error)}</span>
        </div>
      )}
    </div>
  );
}
