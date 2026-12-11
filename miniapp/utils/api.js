// 账号服务（server/auth）的调用封装 + 微信登录 code 的获取。
//
// 接口见 server/auth/README.md：
//   POST /auth/wx/login                  {code, nickname?}          → {token, user}
//   POST /auth/qr/<ticket>/scan                                     → {state:"scanned"}（ticket 也是小程序码 scene）
//   POST /auth/qr/<ticket>/confirm       {code, nickname?}          → {state:"confirmed", token, user}
//   POST /auth/qr/<ticket>/cancel                                   → {state:"canceled"}
//   GET  /auth/devices                   Bearer <token>             → {devices:[…]}
//   GET  /auth/me                        Bearer <token>             → {user}
//   POST /auth/logout                    Bearer <token>

const { BASE_URL, SCAN_PREFIX, MOCK_OPENID } = require("../config");

const MESSAGES = {
  bad_token: "登录已过期，请重新登录",
  not_signed_in: "请先登录",
  no_service: "这个版本没有配置账号服务",
  no_password: "这个账号用微信扫码登录，不需要密码",
  bad_code: "微信登录凭证无效，请重试",
  wx_invalid_code: "微信登录凭证无效，请重新扫码",
  wx_rate_limited: "微信登录太频繁，请稍后再试",
  wx_risky: "微信认为这次登录有风险，已阻止",
  wx_unavailable: "连不上微信服务，请稍后再试",
  wx_not_configured: "服务器还没配置微信登录，请联系管理员",
  wx_mock: "服务器在本地 mock 模式，不能生成真实小程序码",
  wx_code_page_invalid: "小程序还没有发布“确认登录”页面，请先发布新版小程序",
  wx_code_failed: "小程序码生成失败，请稍后重试",
  wx_code_unavailable: "暂时连不上微信，无法生成小程序码",
  wx_credentials_invalid: "微信 AppID / AppSecret 无效，请联系管理员",
  wx_token_failed: "微信登录服务暂时不可用，请稍后重试",
  qr_not_found: "小程序码已过期，请在电脑上刷新小程序码",
  qr_expired: "小程序码已过期，请在电脑上刷新小程序码",
  qr_used: "这个小程序码已经用过了",
  qr_canceled: "这次登录已取消",
  qr_busy: "小程序码正在确认，请稍候",
  too_many_attempts: "操作太频繁，请一分钟后再试",
  too_many_tickets: "操作太频繁，请稍后再试",
  too_many_users: "服务器账号数量已达上限",
  web_not_configured: "管理员还没配置手机控制页",
  device_not_in_account: "这台设备不在当前账号里",
  bad_device: "设备ID不正确",
  network: "网络连接失败，请检查网络后重试",
};

function errorText(err) {
  if (!err) return "操作失败，请重试";
  if (MESSAGES[err.code]) return MESSAGES[err.code];
  if (err.message && err.message !== "request:fail") return err.message;
  return "操作失败，请重试";
}

/** 统一请求：成功返回响应 JSON，失败返回 {code, message, status} */
function request({ path, method = "GET", data, token, timeout = 10000 }) {
  return new Promise((resolve, reject) => {
    const app = getApp();
    const base = (app && app.globalData && app.globalData.baseUrl) || BASE_URL;
    const header = { "content-type": "application/json" };
    if (token) header.Authorization = "Bearer " + token;
    wx.request({
      url: base + path,
      method,
      data,
      header,
      timeout,
      success(res) {
        if (res.statusCode >= 200 && res.statusCode < 300) {
          resolve(res.data);
          return;
        }
        const body = res.data || {};
        const detail = body.error || {};
        reject({
          code: detail.code || "http_" + res.statusCode,
          message: detail.message || "HTTP " + res.statusCode,
          status: res.statusCode,
        });
      },
      fail(err) {
        reject({ code: "network", message: err && err.errMsg, status: 0 });
      },
    });
  });
}

/** wx.login 的一次性 code（每次换 openid 都要新的）；mock 联调时可以固定成 mock-openid:<id> */
function wxLoginCode() {
  if (MOCK_OPENID) return Promise.resolve("mock-openid:" + MOCK_OPENID);
  return new Promise((resolve, reject) => {
    wx.login({
      success(res) {
        if (res.code) resolve(res.code);
        else reject({ code: "no_code", message: "微信没有返回登录 code" });
      },
      fail(err) {
        reject({ code: "wx_login_failed", message: (err && err.errMsg) || "微信登录失败" });
      },
    });
  });
}

function withCode(fn) {
  return wxLoginCode().then(fn);
}

/**
 * 从扫码结果里取票据。支持三种：
 *   niferemote://login/<ticket>
 *   https://host/auth/qr/<ticket>
 *   <ticket>
 */
function parseTicket(raw) {
  if (!raw) return "";
  let text = String(raw).trim();
  try {
    text = decodeURIComponent(text);
  } catch (e) {
    // 保持原样
  }
  let ticket = "";
  if (text.indexOf(SCAN_PREFIX) === 0) {
    ticket = text.slice(SCAN_PREFIX.length);
  } else {
    const marker = "/auth/qr/";
    const at = text.indexOf(marker);
    ticket = at >= 0 ? text.slice(at + marker.length) : text;
  }
  // 去掉查询串 / 末尾的斜杠（票据本身只用 A-Z a-z 0-9 - _）
  ticket = ticket.split(/[?#/]/)[0].trim();
  return /^[A-Za-z0-9_-]{8,}$/.test(ticket) ? ticket : "";
}

const api = {
  errorText,
  parseTicket,

  /** 小程序直接登录（账号由 openid 决定） */
  loginWithWechat(nickname) {
    return withCode((code) =>
      request({ path: "/auth/wx/login", method: "POST", data: { code, nickname: nickname || "" } }),
    );
  },

  /** 扫到码先标记“已扫码”，电脑端马上显示 */
  scan(ticket) {
    return request({ path: "/auth/qr/" + encodeURIComponent(ticket) + "/scan", method: "POST", data: {} });
  },

  /** 确认登录：换一张新 code，服务端用它找 / 建账号并给电脑端发凭证 */
  confirm(ticket, nickname) {
    return withCode((code) =>
      request({
        path: "/auth/qr/" + encodeURIComponent(ticket) + "/confirm",
        method: "POST",
        data: { code, nickname: nickname || "" },
      }),
    );
  },

  cancel(ticket) {
    return request({ path: "/auth/qr/" + encodeURIComponent(ticket) + "/cancel", method: "POST" });
  },

  me(token) {
    return request({ path: "/auth/me", token });
  },

  /** 同一微信账号下的设备（控制码、名字、系统、在线状态） */
  devices(token) {
    return request({ path: "/auth/devices", token }).then((res) => (res && res.devices) || []);
  },

  logout(token) {
    return request({ path: "/auth/logout", method: "POST", token });
  },

  /** 手机控制：拿一个打开网页控制台的短期链接（web-view 用） */
  webLaunch(token, code) {
    return request({
      path: "/auth/web/launch",
      method: "POST",
      token,
      data: { code: String(code) },
    });
  },
};

module.exports = api;
