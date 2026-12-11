// 手机控制页：用 web-view 打开网页控制台的远程窗口。
//
// 地址由首页调 /auth/web/launch 拿到（账号服务签发，网页控制台验证后自动连到指定设备）。
// 画面解码、键鼠输入、配对码、重连都在网页控制台里，小程序只负责把它装进手机。
Page({
  data: {
    url: "",
    error: "",
  },

  onLoad(options) {
    let url = "";
    try {
      url = decodeURIComponent((options && options.url) || "");
    } catch (e) {
      url = "";
    }
    if (!/^https?:\/\//i.test(url)) {
      this.setData({ error: "控制页地址无效，请返回重试" });
      return;
    }
    this.setData({ url });
  },

  /** web-view 里的页面发消息（目前网页控制台不用；留着方便以后加"断开"按钮） */
  onMessage() {},

  back() {
    wx.navigateBack({ delta: 1 });
  },
});
