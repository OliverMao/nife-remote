// 自定义导航栏：状态栏 + 微信胶囊避让 + 可选返回按钮。
// 页面 JSON 里设 "navigationStyle": "custom"，并在页面顶部放 <navbar />。
Component({
  properties: {
    title: { type: String, value: "Nife Remote" },
    subtitle: { type: String, value: "" },
    back: { type: Boolean, value: false },
    home: { type: String, value: "/pages/home/home" },
  },

  data: {
    statusBarHeight: 20,
    navBarHeight: 44,
    rightInset: 16,
  },

  lifetimes: {
    attached() {
      let info = {};
      try {
        info = (wx.getWindowInfo ? wx.getWindowInfo() : wx.getSystemInfoSync()) || {};
      } catch (e) {
        info = {};
      }
      const statusBarHeight = info.statusBarHeight || 20;
      const windowWidth = info.windowWidth || 375;
      let navBarHeight = 44;
      let rightInset = 16;
      try {
        const menu = wx.getMenuButtonBoundingClientRect && wx.getMenuButtonBoundingClientRect();
        if (menu && menu.height && menu.top >= statusBarHeight) {
          const gap = menu.top - statusBarHeight;
          navBarHeight = Math.max(40, Math.min(56, menu.height + gap * 2));
          rightInset = Math.max(16, windowWidth - menu.left + 8);
        }
      } catch (e) {
        // 拿不到胶囊时用默认值
      }
      this.setData({ statusBarHeight, navBarHeight, rightInset });
    },
  },

  methods: {
    goBack() {
      const pages = getCurrentPages();
      if (pages.length > 1) {
        wx.navigateBack({ delta: 1 });
      } else {
        wx.reLaunch({ url: this.data.home });
      }
    },
  },
});
