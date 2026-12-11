// 账号服务地址和存储键。
//
// 正式环境必须是 HTTPS，并在小程序后台「开发管理 → 服务器域名 → request 合法域名」里加上这个域名。
// 本地联调可以填 http://127.0.0.1:8080（微信开发者工具里勾选「不校验合法域名」，
// project.config.json 已经把 urlCheck 关了）。
module.exports = {
  // 换成你自己的账号服务（server/auth）地址，末尾不要带 /
  BASE_URL: "https://nife-remote-auth.yoobit.cn",
  // 二维码内容前缀：和 server/auth 的默认值一致（NIFE_REMOTE_AUTH_PUBLIC_URL 没配时）
  SCAN_PREFIX: "niferemote://login/",
  // 只在本地联调、服务端开了 NIFE_REMOTE_AUTH_WX_MOCK=1 时用：
  // 填一个固定字符串，小程序会用 "mock-openid:<它>" 代替 wx.login 的 code，反复登录还是同一个账号。
  // 生产环境必须留空（真实微信不认识这个 code）。
  MOCK_OPENID: "",
  STORAGE_TOKEN: "nife_token",
  STORAGE_USER: "nife_user",
};
