// 微信小程序 web-view 专用的手机控制页（和网页控制台的 index.html 分开）。
//
// 只做远程控制：打开一个会话、触摸鼠标、软键盘、声音、画质。没有管理界面、没有文件传输、
// 没有端口转发、没有账号登录页——小程序已经登录过，启动链接里的启动令牌 / Cookie 就是身份。
//
// 地址由账号服务的 POST /auth/web/launch 签发，网页控制台验证后跳到：
//   /mobile.html?session=<code + 手机画质>&mobile=1
// 会话本身仍然走同一个 WebSocket 控制端协议（/ws），所以画面解码、配对、重连都是现成的。
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { SessionWindow } from "./components/SessionWindow";
import { WebUnsupported, webUnsupported } from "./components/WebUnsupported";
import { markPlatform } from "./lib/platform";
import { sessionTarget } from "./lib/session-window";
import "./styles.css";

markPlatform();

const root = () => document.getElementById("root")!;

function MobileWebview() {
  const unsupported = webUnsupported();
  if (unsupported) return <WebUnsupported reason={unsupported} />;
  const target = sessionTarget();
  if (!target) {
    return (
      <div className="login-page">
        <div className="login-card">
          <div className="login-name">Nife Remote</div>
          <p className="login-hint">打开方式不对，请回到微信小程序里点“控制”。</p>
        </div>
      </div>
    );
  }
  return <SessionWindow target={target} />;
}

createRoot(root()).render(
  <StrictMode>
    <ErrorBoundary>
      <MobileWebview />
    </ErrorBoundary>
  </StrictMode>,
);
