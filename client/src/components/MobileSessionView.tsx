// 手机 / 微信 web-view 专用的远控界面。
//
// 这里不渲染桌面版的工具栏、显示器标签、窗口按钮和控制中心；只保留：
// * 全屏画面 + 本地缩放
// * 自动隐藏的顶部状态胶囊 / 底部 Dock
// * 可折叠的底部控制抽屉 / 键盘
// * 手势层（虚拟鼠标、右键、滚轮、双指缩放）
//
// 原生导航栏和微信胶囊在小程序页面外层，固定不跟着横屏旋转；页面内部只画一个
// 会自动隐藏的顶部状态条（也当作 navbar，右侧放控制中心开关），其余操作放底部/边缘。
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { api } from "../lib/api";
import { closeTab } from "../lib/actions";
import { useT } from "../lib/i18n";
import { errorText, noticeText, problemText, sessionStateText } from "../lib/messages";
import type { RemoteSession } from "../lib/session";
import { useSession, useSessionTitle } from "../lib/store";
import {
  IconClose,
  IconKeyboard,
  IconRotate,
  IconPower,
  IconRefresh,
  IconSettings,
  IconWarn,
} from "./Icons";
import { MobileKeyboard } from "./MobileKeyboard";
import { QualityPanelBody } from "./QualityPanel";

type Point = { x: number; y: number };
type View = { scale: number; tx: number; ty: number };
type SheetTab = "screen" | "sound" | "input" | "more";
type Rotation = 0 | 90 | -90;
type Viewport = { w: number; h: number };
type Mode = "idle" | "one" | "two" | "pinch" | "scroll" | "pan";

interface Track {
  x: number;
  y: number;
  lastX: number;
  lastY: number;
  startX: number;
  startY: number;
  startTime: number;
}

interface Gesture {
  mode: Mode;
  moved: boolean;
  twoMoved: boolean;
  suppress: boolean;
  startDist: number;
  startCenter: Point;
  startView: View;
  lastCenter: Point;
  scrollX: number;
  scrollY: number;
  twoStart: number;
}

const ZOOM_MIN = 1;
const ZOOM_MAX = 4;
const ONE_SLOP = 8;
const TWO_SLOP = 9;
const PINCH_SLOP = 10;
const LONG_PRESS_MS = 500;
const TWO_TAP_MS = 260;
const QUICK_SIZE = 44;
const QUICK_GAP = 6;
const QUICK_HEIGHT = QUICK_SIZE * 3 + QUICK_GAP * 2;
const UI_HIDE_MS = 3000;
const CURSOR_HIDE_MS = 2000;

const clamp = (n: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, n));
const clamp01 = (n: number) => clamp(Number.isFinite(n) ? n : 0, 0, 1);
const distance = (a: Point, b: Point) => Math.hypot(a.x - b.x, a.y - b.y);
const centerOf = (a: Point, b: Point): Point => ({ x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 });

function clampView(v: View, size: { w: number; h: number }): View {
  const scale = clamp(v.scale, ZOOM_MIN, ZOOM_MAX);
  const contentW = size.w * scale;
  const contentH = size.h * scale;
  const tx = contentW <= size.w ? (size.w - contentW) / 2 : clamp(v.tx, size.w - contentW, 0);
  const ty = contentH <= size.h ? (size.h - contentH) / 2 : clamp(v.ty, size.h - contentH, 0);
  return { scale, tx, ty };
}

function zoomAt(start: View, nextScale: number, center: Point, size: { w: number; h: number }): View {
  const scale = clamp(nextScale, ZOOM_MIN, ZOOM_MAX);
  const ratio = scale / start.scale;
  const tx = center.x - (center.x - start.tx) * ratio;
  const ty = center.y - (center.y - start.ty) * ratio;
  return clampView({ scale, tx, ty }, size);
}

function logicalViewport(rotation: Rotation, viewport: Viewport): Viewport {
  return rotation === 0 ? viewport : { w: viewport.h, h: viewport.w };
}

function logicalPoint(px: number, py: number, rotation: Rotation, viewport: Viewport): Point {
  // 物理坐标（webview 内）→ 逻辑舞台坐标（旋转后的坐标系）
  if (rotation === 90) return { x: py, y: viewport.w - px };
  if (rotation === -90) return { x: viewport.h - py, y: px };
  return { x: px, y: py };
}

function rotationTransform(rotation: Rotation, viewport: Viewport): string | undefined {
  if (rotation === 90) return `translateX(${viewport.w}px) rotate(90deg)`;
  if (rotation === -90) return `translateY(${viewport.h}px) rotate(-90deg)`;
  return undefined;
}

function vibrate(ms = 8) {
  try {
    navigator.vibrate?.(ms);
  } catch {
    // 不支持震动就算了
  }
}

export function MobileSessionView({ s }: { s: RemoteSession }) {
  const t = useT();
  useSession(s);
  const title = useSessionTitle(s);

  const rootRef = useRef<HTMLDivElement>(null);
  const stageRef = useRef<HTMLDivElement>(null);
  const canvasHost = useRef<HTMLDivElement>(null);
  const stageSizeRef = useRef({ w: 1, h: 1 });
  const viewRef = useRef<View>({ scale: 1, tx: 0, ty: 0 });
  const pointers = useRef(new Map<number, Track>());
  const gesture = useRef<Gesture>(emptyGesture());
  const cursorRef = useRef<Point>({ x: 0.5, y: 0.5 });
  const cursorTimer = useRef<number | undefined>(undefined);
  const uiTimer = useRef<number | undefined>(undefined);
  const longPressTimer = useRef<number | undefined>(undefined);
  const twoLongPressTimer = useRef<number | undefined>(undefined);
  const longPressActive = useRef(false);
  const twoLongPressActive = useRef(false);
  // 悬浮按钮组：归一化坐标（0..1），旋转/尺寸变化时仍落在同一逻辑角落。
  const [floatPos, setFloatPos] = useState<Point>({ x: 0.96, y: 0.04 });
  const floatDrag = useRef<{
    id: number;
    startX: number;
    startY: number;
    startLeft: number;
    startTop: number;
    moved: boolean;
  } | null>(null);

  const [view, setViewState] = useState<View>({ scale: 1, tx: 0, ty: 0 });
  const [cursor, setCursorState] = useState<Point>({ x: 0.5, y: 0.5 });
  const [cursorPx, setCursorPx] = useState<Point | null>(null);
  const [cursorOn, setCursorOn] = useState(false);
  const [ui, setUi] = useState(true);
  const [uiTick, setUiTick] = useState(0);
  const [sheet, setSheet] = useState<SheetTab | null>(null);
  const [keyboard, setKeyboard] = useState(false);
  const [pairing, setPairing] = useState("");
  const [toast, setToast] = useState<string | null>(null);
  const [rotation, setRotation] = useState<Rotation>(90);
  const [viewport, setViewport] = useState<Viewport>(() => ({
    w: typeof window === "undefined" ? 390 : (window.visualViewport?.width || window.innerWidth),
    h: typeof window === "undefined" ? 844 : (window.visualViewport?.height || window.innerHeight),
  }));

  const setView = useCallback((next: View) => {
    viewRef.current = next;
    setViewState(next);
  }, []);
  const setCursor = useCallback((next: Point) => {
    const p = { x: clamp01(next.x), y: clamp01(next.y) };
    cursorRef.current = p;
    setCursorState(p);
  }, []);
  const showUi = useCallback(() => {
    setUi(true);
    setUiTick((n) => n + 1);
  }, []);
  const showCursor = useCallback(() => {
    setCursorOn(true);
    window.clearTimeout(cursorTimer.current);
    cursorTimer.current = window.setTimeout(() => setCursorOn(false), CURSOR_HIDE_MS);
  }, []);

  // 组件卸载 / 会话断开时，别把长按的左键留在远端。
  useEffect(() => () => {
    window.clearTimeout(longPressTimer.current);
    window.clearTimeout(twoLongPressTimer.current);
    if (longPressActive.current) s.mobileButton("left", false);
  }, [s]);

  const needsPairing =
    s.state === "closed" &&
    (s.closedReason?.kind === "pairingRequired" ||
      s.closedReason?.kind === "pairingFailed" ||
      s.closedReason?.kind === "pairingUnavailable" ||
      s.closedReason?.kind === "hostKeyChanged");

  // 把 canvas 挂到手机自己的舞台里（不是桌面 SessionView 的 CanvasHost）。
  useLayoutEffect(() => {
    const host = canvasHost.current;
    if (!host) return;
    s.attach(host);
    s.setInteractive(true);
    return () => {
      s.setInteractive(false);
      s.detach();
    };
  }, [s]);

  // 系统软键盘弹起 / 页面尺寸变化：读 visualViewport。旋转是网页内部做的，不用 orientation 事件。
  useEffect(() => {
    const vv = window.visualViewport;
    const update = () => setViewport({
      w: Math.max(1, vv?.width || window.innerWidth),
      h: Math.max(1, vv?.height || window.innerHeight),
    });
    update();
    vv?.addEventListener("resize", update);
    window.addEventListener("resize", update);
    // WKWebView 有时在 focus 后几百毫秒才更新 visualViewport
    const onFocus = () => window.setTimeout(update, 250);
    window.addEventListener("focusin", onFocus);
    window.addEventListener("focusout", onFocus);
    return () => {
      vv?.removeEventListener("resize", update);
      window.removeEventListener("resize", update);
      window.removeEventListener("focusin", onFocus);
      window.removeEventListener("focusout", onFocus);
    };
  }, []);

  // 逻辑舞台尺寸（横屏时宽高交换）：旋转 / 键盘缩放后清掉越界平移。
  useEffect(() => {
    const size = logicalViewport(rotation, viewport);
    stageSizeRef.current = size;
    const next = clampView(viewRef.current, size);
    if (next.scale !== viewRef.current.scale || next.tx !== viewRef.current.tx || next.ty !== viewRef.current.ty) {
      setView(next);
    }
    // 旋转后 host 的布局宽高变了，让会话重新按逻辑尺寸 fit 一次
    const id = requestAnimationFrame(() => s.refreshLayout());
    return () => cancelAnimationFrame(id);
  }, [rotation, viewport.w, viewport.h, s, setView]);

  // 光标位置：用 canvas 在逻辑舞台里的 offset 计算，避开旋转后 getBoundingClientRect 的轴对齐问题。
  useEffect(() => {
    const c = s.canvas;
    const cw = c.offsetWidth || 0;
    const ch = c.offsetHeight || 0;
    if (!cw || !ch) return;
    const scale = view.scale;
    setCursorPx({
      x: c.offsetLeft * scale + view.tx + cursor.x * cw * scale,
      y: c.offsetTop * scale + view.ty + cursor.y * ch * scale,
    });
  }, [cursor, view, s, rotation, viewport.w, viewport.h]);

  // UI 自动隐藏。抽屉 / 键盘 / 配对 / 非 live 状态时保持显示。
  useEffect(() => {
    window.clearTimeout(uiTimer.current);
    if (!ui || sheet || keyboard || needsPairing || s.state !== "live") return;
    uiTimer.current = window.setTimeout(() => setUi(false), UI_HIDE_MS);
    return () => window.clearTimeout(uiTimer.current);
  }, [ui, uiTick, sheet, keyboard, needsPairing, s.state]);


  useEffect(() => {
    if (!toast) return;
    const id = window.setTimeout(() => setToast(null), 2400);
    return () => window.clearTimeout(id);
  }, [toast]);

  useEffect(() => {
    if (!needsPairing) setPairing("");
  }, [needsPairing]);

  const logicalFromEvent = useCallback(
    (e: ReactPointerEvent<HTMLElement>): Point => {
      const root = rootRef.current;
      const rr = root?.getBoundingClientRect();
      const px = e.clientX - (rr?.left ?? 0);
      const py = e.clientY - (rr?.top ?? 0);
      return logicalPoint(px, py, rotation, viewport);
    },
    [rotation, viewport],
  );

  const stageDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    e.stopPropagation();
    if (pointers.current.size >= 2) return;
    if (pointers.current.size === 0) gesture.current.suppress = false;
    const now = performance.now();
    const p = logicalFromEvent(e);
    pointers.current.set(e.pointerId, {
      x: p.x,
      y: p.y,
      lastX: p.x,
      lastY: p.y,
      startX: p.x,
      startY: p.y,
      startTime: now,
    });
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      // 某些 WebView 不支持捕获
    }
    setUi(false);
    if (pointers.current.size === 1) {
      gesture.current = {
        ...emptyGesture(),
        mode: "one",
        startView: viewRef.current,
        startCenter: p,
        lastCenter: p,
        twoStart: now,
      };
      twoLongPressActive.current = false;
      window.clearTimeout(twoLongPressTimer.current);
      window.clearTimeout(longPressTimer.current);
      longPressActive.current = false;
      longPressTimer.current = window.setTimeout(() => {
        if (pointers.current.size !== 1 || gesture.current.mode !== "one" || gesture.current.moved) return;
        longPressActive.current = true;
        s.mobileButton("left", true);
        vibrate(12);
      }, LONG_PRESS_MS);
    } else if (pointers.current.size === 2) {
      window.clearTimeout(longPressTimer.current);
      if (longPressActive.current) {
        s.mobileButton("left", false);
        longPressActive.current = false;
      }
      window.clearTimeout(twoLongPressTimer.current);
      twoLongPressActive.current = false;
      const [a, b] = [...pointers.current.values()];
      const center = centerOf({ x: a.x, y: a.y }, { x: b.x, y: b.y });
      gesture.current = {
        ...emptyGesture(),
        mode: "two",
        startView: viewRef.current,
        startDist: Math.max(1, distance({ x: a.x, y: a.y }, { x: b.x, y: b.y })),
        startCenter: center,
        lastCenter: center,
        twoStart: now,
      };
      twoLongPressTimer.current = window.setTimeout(() => {
        const current = gesture.current;
        if (pointers.current.size !== 2 || current.mode !== "two" || current.twoMoved) return;
        twoLongPressActive.current = true;
        current.mode = "scroll";
        current.scrollX = 0;
        current.scrollY = 0;
        const [a2, b2] = [...pointers.current.values()];
        current.lastCenter = centerOf({ x: a2.x, y: a2.y }, { x: b2.x, y: b2.y });
        vibrate(12);
      }, LONG_PRESS_MS);
    }
  };

  const stageMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const track = pointers.current.get(e.pointerId);
    if (!track || gesture.current.suppress) return;
    e.preventDefault();
    e.stopPropagation();
    const p = logicalFromEvent(e);
    track.x = p.x;
    track.y = p.y;
    const g = gesture.current;
    const size = stageSizeRef.current;

    if (g.mode === "one" && pointers.current.size === 1) {
      if (!g.moved && distance(p, { x: track.startX, y: track.startY }) > ONE_SLOP) {
        g.moved = true;
        window.clearTimeout(longPressTimer.current);
      }
      // 长按已经按下了左键：保持按住，不把移动误当成拖动/点击。
      if (longPressActive.current) {
        track.lastX = p.x;
        track.lastY = p.y;
        return;
      }
      if (g.moved) {
        const c = s.canvas;
        const cw = c.offsetWidth * viewRef.current.scale;
        const ch = c.offsetHeight * viewRef.current.scale;
        const dx = p.x - track.lastX;
        const dy = p.y - track.lastY;
        if (cw > 0 && ch > 0) {
          setCursor({ x: cursorRef.current.x + dx / cw, y: cursorRef.current.y + dy / ch });
          s.mobileMove(cursorRef.current.x, cursorRef.current.y);
          showCursor();
        }
      }
      track.lastX = p.x;
      track.lastY = p.y;
      return;
    }

    if (
      pointers.current.size !== 2 ||
      (g.mode !== "two" && g.mode !== "pinch" && g.mode !== "scroll" && g.mode !== "pan")
    ) {
      return;
    }
    const [a, b] = [...pointers.current.values()];
    const pa = { x: a.x, y: a.y };
    const pb = { x: b.x, y: b.y };
    const d = distance(pa, pb);
    const c = centerOf(pa, pb);

    if (g.mode === "two" && !twoLongPressActive.current) {
      if (Math.abs(d - g.startDist) > PINCH_SLOP) {
        g.mode = "pinch";
        g.twoMoved = true;
        window.clearTimeout(twoLongPressTimer.current);
      } else if (distance(c, g.startCenter) > TWO_SLOP) {
        // 未长按前移动：放大时仍可平移；1x 时不再直接滚动，避免和“长按后滚轮”冲突。
        if (viewRef.current.scale > 1.001) {
          g.mode = "pan";
          g.lastCenter = c;
        }
        g.twoMoved = true;
        window.clearTimeout(twoLongPressTimer.current);
      }
    }

    if (g.mode === "pinch") {
      const next = zoomAt(g.startView, g.startView.scale * (d / g.startDist), g.startCenter, size);
      setView(next);
      return;
    }

    if (g.mode === "pan") {
      const dx = c.x - g.lastCenter.x;
      const dy = c.y - g.lastCenter.y;
      const v = viewRef.current;
      setView(clampView({ scale: v.scale, tx: v.tx + dx, ty: v.ty + dy }, size));
      g.lastCenter = c;
      return;
    }

    if (g.mode === "scroll") {
      // 双指长按后只按逻辑舞台的纵向移动发滚轮；logicalFromEvent 已经把旋转换算回
      // 当前画面坐标系，所以竖屏、90°、-90° 下“往画面上方拖”都是同一个方向。
      g.scrollY += c.y - g.lastCenter.y;
      g.lastCenter = c;
      if (Math.abs(g.scrollY) >= 8) {
        // 手指向下拖 = 内容向下 = 滚轮向上
        s.mobileWheel(0, -g.scrollY * 2);
        g.scrollY = 0;
      }
    }
  };

  const stageUp = (e: ReactPointerEvent<HTMLDivElement>) => {
    const track = pointers.current.get(e.pointerId);
    if (!track) return;
    e.preventDefault();
    e.stopPropagation();
    pointers.current.delete(e.pointerId);
    const g = gesture.current;
    window.clearTimeout(longPressTimer.current);
    window.clearTimeout(twoLongPressTimer.current);

    if (g.suppress) {
      if (pointers.current.size === 0) gesture.current = emptyGesture();
      return;
    }

    if (g.mode === "one" && pointers.current.size === 0) {
      const duration = performance.now() - track.startTime;
      if (longPressActive.current) {
        // 长按结束：只松开左键，不再补一次单击。
        s.mobileButton("left", false);
        longPressActive.current = false;
        vibrate(7);
      } else if (!g.moved && duration < LONG_PRESS_MS) {
        // 单击只发左键，不发送 mouseMove：光标停在当前位置。
        s.mobileButton("left", true);
        s.mobileButton("left", false);
        vibrate(7);
      }
      twoLongPressActive.current = false;
      gesture.current = emptyGesture();
      return;
    }

    const twoFingerMode = g.mode === "two" || g.mode === "pinch" || g.mode === "scroll" || g.mode === "pan";
    if (twoFingerMode && pointers.current.size === 0) {
      const mode = g.mode;
      const duration = performance.now() - g.twoStart;
      if (mode === "two" && !g.twoMoved && duration <= TWO_TAP_MS) {
        // 双指轻点：在当前光标位置右键。还没有光标时用屏幕中心。
        // 右键只发送按键，不发送 mouseMove：不移动当前远程光标
        s.mobileButton("right", true);
        s.mobileButton("right", false);
        vibrate(10);
      }
      if (mode === "pinch" && viewRef.current.scale < 1.02) {
        setView({ scale: 1, tx: 0, ty: 0 });
      }
      twoLongPressActive.current = false;
      gesture.current = emptyGesture();
      return;
    }

    // 双指手势中先抬起一根：保留当前模式，等最后一根抬起再判断是“双指轻点”还是滚动/缩放结束。
    // 剩下那根手指的移动不会进入单指分支（下面 stageMove 只在 mode=one 时处理单指移动）。
    if (pointers.current.size > 0) return;
    gesture.current = emptyGesture();
  };

  const stageCancel = () => {
    pointers.current.clear();
    window.clearTimeout(longPressTimer.current);
    window.clearTimeout(twoLongPressTimer.current);
    if (longPressActive.current) s.mobileButton("left", false);
    longPressActive.current = false;
    twoLongPressActive.current = false;
    gesture.current = emptyGesture();
  };

  const resetZoom = () => {
    setView({ scale: 1, tx: 0, ty: 0 });
    showUi();
  };

  const rotationLabel = (r: Rotation) =>
    r === 90 ? t("mobile.rotateRight") : r === -90 ? t("mobile.rotateLeft") : t("mobile.portrait");

  const applyRotation = (next: Rotation) => {
    setRotation(next);
    setView({ scale: 1, tx: 0, ty: 0 });
    setToast(rotationLabel(next));
    showUi();
  };

  const cycleRotation = () => {
    applyRotation(rotation === 0 ? 90 : rotation === 90 ? -90 : 0);
  };

  const openKeyboard = () => {
    setSheet(null);
    setKeyboard(true);
    showUi();
  };

  const closeKeyboard = () => {
    setKeyboard(false);
    showUi();
  };

  const toggleSheet = () => {
    closeKeyboard();
    setSheet((current) => (current ? null : "screen"));
    showUi();
  };

  const toastFor = (msg: string) => setToast(msg);

  // 第一次连上时给一次极短的手势提示，之后不再打扰。
  const hinted = useRef(false);
  useEffect(() => {
    if (s.state !== "live" || hinted.current) return;
    hinted.current = true;
    setToast(t("mobile.gestureHint"));
  }, [s.state, t]);

  const statusRtt = s.stats.rttMs == null ? null : Math.round(s.stats.rttMs);
  const live = s.state === "live";

  const logical = logicalViewport(rotation, viewport);
  const transform = rotationTransform(rotation, viewport);

  return (
    <div className="mob-root" ref={rootRef} style={{ width: viewport.w, height: viewport.h }}>
      <div className="mob-rotator" style={{ width: logical.w, height: logical.h, transform }}>
        <div className="mob-stage" ref={stageRef}>
        <div
          className="mob-zoom"
          style={{ transform: `translate3d(${view.tx}px, ${view.ty}px, 0) scale(${view.scale})` }}
        >
          <div className="mob-canvas-host" ref={canvasHost} />
        </div>

        <div
          className="mob-gesture"
          onPointerDown={stageDown}
          onPointerMove={stageMove}
          onPointerUp={stageUp}
          onPointerCancel={stageCancel}
          onContextMenu={(e) => e.preventDefault()}
        />

        {cursorPx && (
          <div
            className="mob-cursor"
            style={{ left: cursorPx.x, top: cursorPx.y, opacity: cursorOn ? 1 : 0 }}
          />
        )}

        <div className="mob-edge mob-edge-top" onPointerDown={(e) => { e.stopPropagation(); showUi(); }} />
        <div className="mob-edge mob-edge-bottom" onPointerDown={(e) => { e.stopPropagation(); showUi(); }} />
        <div className="mob-handle" onPointerDown={(e) => { e.stopPropagation(); showUi(); }} />

        <div className={`mob-status ${ui ? "show" : ""}`}>
          <span className={`dot ${s.state}`} />
          <span className="mob-status-name">{title || s.hostName || t("session.remoteComputer")}</span>
          {statusRtt != null && <span className="mob-status-rtt">{statusRtt} ms</span>}
          {view.scale > 1.01 && <span className="mob-status-zoom">{view.scale.toFixed(1)}×</span>}
        </div>

        {s.notice && (
          <button className="mob-notice" onClick={() => s.dismissNotice()}>
            <IconWarn size={15} />
            <span>{noticeText(s.notice)}</span>
          </button>
        )}
        {toast && <div className="mob-toast">{toast}</div>}

        <div
          className="mob-quick"
          style={{
            left: floatPos.x * Math.max(0, logical.w - QUICK_SIZE),
            top: floatPos.y * Math.max(0, logical.h - QUICK_HEIGHT),
          }}
        >
          <button
            className={`mob-quick-btn ${sheet ? "on" : ""}`}
            aria-label={t("menu.title")}
            title={t("menu.title")}
            onPointerDown={(e) => {
              e.preventDefault();
              e.stopPropagation();
              try {
                e.currentTarget.setPointerCapture(e.pointerId);
              } catch {
                // 某些 WebView 不支持捕获
              }
              const p = logicalFromEvent(e);
              const size = logicalViewport(rotation, viewport);
              const maxX = Math.max(1, size.w - QUICK_SIZE);
              const maxY = Math.max(1, size.h - QUICK_HEIGHT);
              floatDrag.current = {
                id: e.pointerId,
                startX: p.x,
                startY: p.y,
                startLeft: floatPos.x * maxX,
                startTop: floatPos.y * maxY,
                moved: false,
              };
            }}
            onPointerMove={(e) => {
              const d = floatDrag.current;
              if (!d || d.id !== e.pointerId) return;
              e.preventDefault();
              e.stopPropagation();
              const p = logicalFromEvent(e);
              const dx = p.x - d.startX;
              const dy = p.y - d.startY;
              if (Math.abs(dx) > 4 || Math.abs(dy) > 4) d.moved = true;
              const size = logicalViewport(rotation, viewport);
              const maxX = Math.max(1, size.w - QUICK_SIZE);
              const maxY = Math.max(1, size.h - QUICK_HEIGHT);
              setFloatPos({
                x: clamp01((d.startLeft + dx) / maxX),
                y: clamp01((d.startTop + dy) / maxY),
              });
            }}
            onPointerUp={(e) => {
              const d = floatDrag.current;
              if (!d || d.id !== e.pointerId) return;
              e.preventDefault();
              e.stopPropagation();
              floatDrag.current = null;
              if (!d.moved) toggleSheet();
            }}
            onPointerCancel={(e) => {
              if (floatDrag.current?.id === e.pointerId) floatDrag.current = null;
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                e.stopPropagation();
                toggleSheet();
              }
            }}
          >
            {sheet ? <IconClose size={18} /> : <IconSettings size={18} />}
          </button>
          <button
            className={`mob-quick-btn ${keyboard ? "on" : ""}`}
            onClick={() => (keyboard ? closeKeyboard() : openKeyboard())}
            aria-label={t("mobile.keyboard")}
            title={t("mobile.keyboard")}
          >
            <IconKeyboard size={18} />
          </button>
          <button
            className={`mob-quick-btn ${rotation !== 0 ? "on" : ""}`}
            onClick={cycleRotation}
            aria-label={t("mobile.orientation")}
            title={t("mobile.orientation")}
          >
            <IconRotate size={18} />
          </button>
        </div>

        {sheet && (
          <MobileSheet
            s={s}
            tab={sheet}
            onTab={setSheet}
            onClose={() => setSheet(null)}
            onKeyboard={openKeyboard}
            onToast={toastFor}
            onResetZoom={resetZoom}
            rotation={rotation}
            onRotation={applyRotation}
          />
        )}
        {keyboard && (
          <MobileKeyboard s={s} rotation={rotation} onClose={closeKeyboard} />
        )}

        {!live && (
          <MobileOverlay
            s={s}
            needsPairing={needsPairing}
            pairing={pairing}
            setPairing={setPairing}
            onClose={() => closeTab(s.id)}
          />
        )}
        </div>
      </div>
    </div>
  );
}

function emptyGesture(): Gesture {
  return {
    mode: "idle",
    moved: false,
    twoMoved: false,
    suppress: false,
    startDist: 1,
    startCenter: { x: 0, y: 0 },
    startView: { scale: 1, tx: 0, ty: 0 },
    lastCenter: { x: 0, y: 0 },
    scrollX: 0,
    scrollY: 0,
    twoStart: 0,
  };
}

function MobileOverlay({
  s,
  needsPairing,
  pairing,
  setPairing,
  onClose,
}: {
  s: RemoteSession;
  needsPairing: boolean;
  pairing: string;
  setPairing: (v: string) => void;
  onClose: () => void;
}) {
  const t = useT();
  const closed = s.state === "closed";
  return (
    <div className="mob-overlay">
      <div className="mob-overlay-card">
        {closed ? <IconWarn size={26} /> : <span className="spinner large" />}
        <div className="mob-overlay-title">
          {closed
            ? needsPairing
              ? t("connect.pairing")
              : s.retries > 0
                ? t("session.reconnectFailed")
                : t("session.lost")
            : s.state === "approving"
              ? t("session.approving", { name: s.hostName || t("session.remoteComputer") })
              : s.state === "waiting"
                ? t("session.waiting")
                : s.state === "reconnecting"
                  ? t("session.reconnecting")
                  : t("session.connecting")}
        </div>
        {closed && !needsPairing && (
          <div className="mob-overlay-text">{s.closedReason ? problemText(s.closedReason) : t("session.ended")}</div>
        )}
        {closed && needsPairing && (
          <input
            className="mob-pairing"
            value={pairing}
            inputMode="numeric"
            autoComplete="off"
            autoFocus
            placeholder="000 000"
            aria-label={t("connect.pairing")}
            onChange={(e) => setPairing(e.target.value.replace(/\D/g, "").slice(0, 6))}
            onKeyDown={(e) => {
              if (e.key === "Enter" && pairing.length === 6) s.pairWith(pairing);
            }}
          />
        )}
        {!closed && <div className="mob-overlay-text">{sessionStateText(s)}</div>}
        <div className="mob-overlay-actions">
          {needsPairing ? (
            <button className="mob-primary" disabled={pairing.length !== 6} onClick={() => s.pairWith(pairing)}>
              <IconRefresh size={16} />
              {t("connect.go")}
            </button>
          ) : closed ? (
            <button className="mob-primary" onClick={() => s.reconnect()}>
              <IconRefresh size={16} />
              {t("session.reconnect")}
            </button>
          ) : null}
          <button className="mob-ghost" onClick={onClose}>
            {t("session.close")}
          </button>
        </div>
      </div>
    </div>
  );
}

function MobileSheet({
  s,
  tab,
  onTab,
  onClose,
  onKeyboard,
  onToast,
  onResetZoom,
  rotation,
  onRotation,
}: {
  s: RemoteSession;
  tab: SheetTab;
  onTab: (t: SheetTab) => void;
  onClose: () => void;
  onKeyboard: () => void;
  onToast: (msg: string) => void;
  onResetZoom: () => void;
  rotation: Rotation;
  onRotation: (r: Rotation) => void;
}) {
  const t = useT();
  useSession(s);

  const typeClipboard = async () => {
    try {
      const text = await api.localClipboardText();
      if (!text) return onToast(t("session.noClipboard"));
      s.sendText(text);
      onToast(t("session.typed", { n: text.length }));
    } catch (e) {
      onToast(errorText(e));
    }
  };

  return (
    <div className="mob-sheet-layer" onPointerDown={onClose}>
      <div className="mob-sheet" onPointerDown={(e) => e.stopPropagation()}>
        <div className="mob-tabs" role="tablist">
          {(["screen", "sound", "input", "more"] as SheetTab[]).map((x) => (
            <button
              key={x}
              className={tab === x ? "active" : ""}
              onClick={() => onTab(x)}
              role="tab"
              aria-selected={tab === x}
            >
              {t(`mobile.${x}`)}
            </button>
          ))}
        </div>
        <div className="mob-sheet-body">
          {tab === "screen" && (
            <div className="mob-quality">
              <QualityPanelBody s={s} />
              <button className="mob-row" onClick={onResetZoom}>
                <span>{t("mobile.zoomReset")}</span>
                <span>{t("mobile.zoom")}</span>
              </button>
              {s.displays.length > 1 && (
                <div className="mob-block">
                  <span className="mob-label">{t("session.display", { n: s.currentDisplay + 1 })}</span>
                  <div className="mob-seg">
                    {s.displays.map((d) => (
                      <button
                        key={d.index}
                        className={d.index === s.currentDisplay ? "active" : ""}
                        onClick={() => s.selectDisplay(d.index)}
                      >
                        {d.index + 1}
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </div>
          )}

          {tab === "sound" && (
            <div className="mob-rows">
              <label className="mob-row">
                <span>{t("session.playSound")}</span>
                <input
                  type="checkbox"
                  className="switch"
                  checked={s.audioEnabled}
                  onChange={(e) => s.setAudioEnabled(e.target.checked)}
                />
              </label>
              <label className={`mob-row ${s.audioEnabled ? "" : "disabled"}`}>
                <span>{t("session.avSync")}</span>
                <input
                  type="checkbox"
                  className="switch"
                  checked={s.avSync}
                  disabled={!s.audioEnabled}
                  onChange={(e) => s.setAvSync(e.target.checked)}
                />
              </label>
              {s.micState !== null && s.micState !== "unsupported" && (
                <label className="mob-row">
                  <span>{t("mic.send")}</span>
                  <input
                    type="checkbox"
                    className="switch"
                    checked={s.micEnabled}
                    onChange={(e) => s.setMicEnabled(e.target.checked)}
                  />
                </label>
              )}
              <label className="mob-row">
                <span>{t("session.clipSync")}</span>
                <input
                  type="checkbox"
                  className="switch"
                  checked={s.clipboardSync}
                  onChange={(e) => s.setClipboardSync(e.target.checked)}
                />
              </label>
            </div>
          )}

          {tab === "input" && (
            <div className="mob-rows">
              <button className="mob-row" onClick={onKeyboard}>
                <span>{t("mobile.keyboard")}</span>
                <IconKeyboard size={18} />
              </button>
              <button className="mob-row" onClick={typeClipboard}>
                <span>{t("session.clipType")}</span>
                <IconKeyboard size={18} />
              </button>
              <div className="mob-block">
                <span className="mob-label">{t("session.shortcuts")}</span>
                <div className="mob-keys">
                  {SHORT_KEYS.map(([label, keys]) => (
                    <button key={label} onClick={() => s.sendCombo(keys)}>
                      {label}
                    </button>
                  ))}
                  {s.hostActions.map((a) => (
                    <button key={a} onClick={() => s.sendSystem(a)}>
                      {t(`action.${a}` as const)}
                    </button>
                  ))}
                </div>
              </div>
            </div>
          )}

          {tab === "more" && (
            <div className="mob-rows">
              <div className="mob-block">
                <span className="mob-label">{t("mobile.orientation")}</span>
                <div className="mob-seg">
                  <button className={rotation === 0 ? "active" : ""} onClick={() => onRotation(0)}>
                    {t("mobile.portrait")}
                  </button>
                  <button className={rotation === 90 ? "active" : ""} onClick={() => onRotation(90)}>
                    {t("mobile.rotateRight")}
                  </button>
                  <button className={rotation === -90 ? "active" : ""} onClick={() => onRotation(-90)}>
                    {t("mobile.rotateLeft")}
                  </button>
                </div>
              </div>
              <div className="mob-block">
                <span className="mob-label">{t("session.scale")}</span>
                <div className="mob-seg">
                  <button className={s.scaleMode === "fit" ? "active" : ""} onClick={() => s.setScaleMode("fit")}>
                    {t("session.fit")}
                  </button>
                  <button className={s.scaleMode === "native" ? "active" : ""} onClick={() => s.setScaleMode("native")}>
                    {t("session.native")}
                  </button>
                </div>
              </div>
              <button className="mob-row" onClick={() => s.setClipboardSync(!s.clipboardSync)}>
                <span>{t("session.clipSync")}</span>
                <span>{s.clipboardSync ? "✓" : ""}</span>
              </button>
              <button className="mob-row danger" onClick={() => closeTab(s.id)}>
                <span>{t("session.disconnect")}</span>
                <IconPower size={18} />
              </button>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

const SHORT_KEYS: [string, string[]][] = [
  ["Esc", ["Escape"]],
  ["Tab", ["Tab"]],
  ["Enter", ["Enter"]],
  ["Backspace", ["Backspace"]],
  ["Ctrl+C", ["ControlLeft", "KeyC"]],
  ["Ctrl+V", ["ControlLeft", "KeyV"]],
  ["Ctrl+Z", ["ControlLeft", "KeyZ"]],
  ["Alt+Tab", ["AltLeft", "Tab"]],
  ["Win", ["MetaLeft"]],
  ["Ctrl+Alt+Del", ["ControlLeft", "AltLeft", "Delete"]],
];
