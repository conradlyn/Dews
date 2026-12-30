# 前端动效生命周期规范

本规范约束 Dews 前端一切**随时间推进的资源**：动画帧、定时器、观察器、事件监听、外部句柄。

适用范围：`src/**/*.tsx`、`src/**/*.ts`，以及注入阅读 iframe 的 `src-tauri/src/data/article_html.rs` 脚本部分。

---

## 一、为什么有这份规范

1.7.0 的一轮工作是消除内存峰值：base64 不再贯穿存储/IPC/WebView，图片下载有全局并发与字节预算，内存缓存全部有界，窗口隐藏时卸载阅读 iframe。这轮优化如果被一个随手写的 `setInterval` 破坏，前面的工作就白做了。

Dews 是一个**长期驻留**的桌面应用：托盘常驻、后台同步可能连续跑数小时。泄漏在这里不会立刻暴露，只会缓慢地吃掉内存，直到用户重启。

规范来自 LeiBox 的 `motion-runtime.ts`（一份公开的、零第三方依赖的动效组件运行时）。它没有引入任何代码，这里只吸收它的**纪律**。

---

## 二、核心规则

### 规则 1：注册即必须清理

任何 `setTimeout` / `setInterval` / `requestAnimationFrame` / `ResizeObserver` / `IntersectionObserver` / `addEventListener` / 动态 `import()`，都必须在**同一个 effect 或同一处逻辑**中成对释放。

```ts
useEffect(() => {
  const observer = new ResizeObserver(onResize);
  observer.observe(el);
  return () => observer.disconnect();   // ← 必须
}, [onResize]);
```

**判定标准**：把这段 effect 抽出来，能不能只看 cleanup 就知道释放了什么？不能，就是漏了。

### 规则 2：重复触发的资源用 ref 持有并先清旧的

一个动作可能被触发多次（重复同步、连续搜索、反复拖拽）。资源必须存在 ref 里，触发新一次前先清掉旧的：

```ts
const timer = useRef<number | null>(null);

const notify = useCallback((text: string) => {
  if (timer.current !== null) window.clearTimeout(timer.current);  // ← 先清旧的
  timer.current = window.setTimeout(() => {
    timer.current = null;
    setToast(null);
  }, 3600);
}, []);
```

定时器回调里要把 ref 置回 `null`，否则下次 `clearTimeout` 会清一个已经执行过的句柄。

### 规则 3：组件卸载时清掉所有待触发的回调

即使只触发一次，卸载后触发的 `setState` 也是往死组件里写。用一个统一的卸载清理：

```ts
useEffect(
  () => () => {
    if (timer.current !== null) window.clearTimeout(timer.current);
  },
  [],
);
```

### 规则 4：rAF 必须可取消，且用 ref 而非局部变量

局部 `let raf = 0` 在 effect 重跑时会丢帧——旧的那一帧已经排进队列，cleanup 拿不到句柄就取消不了。

```ts
const rafRef = useRef<number | null>(null);
// 启动
rafRef.current = requestAnimationFrame(onFrame);
// 取消
if (rafRef.current !== null) {
  cancelAnimationFrame(rafRef.current);
  rafRef.current = null;
}
```

需要链式 rAF（第二帧依赖第一帧）时，**两个句柄都要存**（`ArticleList.tsx` 的选中行滚动就是这种，两个都要在 cleanup 里取消）。

### 规则 5：rAF 回调里不读会变的闭包变量

回调排队到下一帧才执行，闭包捕获的是排队那一刻的值。需要最新值就用 ref：

```ts
const widthRef = useRef(0);
// ...
rafRef.current = requestAnimationFrame(() => {
  setWidth(widthRef.current);   // ← 读 ref，拿的是执行时的最新值
});
```

### 规则 6：不可见时停止推进

窗口隐藏时，屏幕上什么都看不见，但动画帧照样在跑。`dews-window-hidden` 这个 body class 已经存在，用于关闭 `backdrop-filter`；现在同样用于暂停所有 CSS 动画：

```css
body.dews-window-hidden *,
body.dews-window-hidden *::before,
body.dews-window-hidden *::after {
  animation-play-state: paused !important;
}
```

`paused` 保留当前帧，恢复显示时从暂停处继续，不会跳帧。

JS 侧的等价纪律：长时间运行的循环（如 `ArticleList` 的滚动区间计算）在窗口隐藏时应停止推进，而不是继续算。

### 规则 7：尊重 `prefers-reduced-motion`

`src/styles.css` 已有全局兜底：

```css
@media (prefers-reduced-motion: reduce) {
  *, *::before, *::after {
    animation-duration: 0.001ms !important;
    animation-iteration-count: 1 !important;
    transition-duration: 0.001ms !important;
    scroll-behavior: auto !important;
  }
}
```

新增动画不需要单独处理，但**新增的 JS 驱动动画**（rAF 循环）不受这条 CSS 约束，需要自己读 `window.matchMedia("(prefers-reduced-motion: reduce)")` 判断是否跳过。

### 规则 8：动画不进入阅读 iframe

阅读正文通过 `srcDoc` 注入 iframe。**任何动画代码都不要写进 iframe 文档**——每篇文章都会带一份，srcDoc 体积按文章数线性膨胀，且 iframe 内的动画不受主窗口的 `dews-window-hidden` 控制。

需要动画的交互反馈放在 iframe 之外（React 树里）。

### 规则 9：iframe 内的监听器必须随文档一起释放

阅读 iframe 每次换文章都重建文档。挂在 `contentDocument` / `contentWindow` 上的监听器、观察器，必须在文档卸载时清掉：

```ts
const cleanup = () => {
  ro.disconnect();
  win.removeEventListener("scroll", onScroll);
  doc.removeEventListener("contextmenu", onContextMenu);
  doc.removeEventListener("keydown", onKeyDown);
};
```

`ReadingPane.tsx` 的 `cleanupRef` 就是这个模式，注入 `article_html.rs` 的脚本也要遵守同样的纪律。

---

## 三、注入 iframe 的脚本（`article_html.rs`）

这部分是纯 JS 字符串，运行环境是 iframe 文档，没有 React 的 cleanup 机制。规则：

- 事件监听用 `{ passive: true }`（滚动监听），或自己记录并在 `pagehide` / `beforeunload` 时移除
- `requestAnimationFrame` 循环必须能被取消：保存句柄，在文档卸载时 `cancelAnimationFrame`
- 观察器（`ResizeObserver` / `MutationObserver`）必须 `disconnect`
- `setTimeout` / `setInterval` 必须有对应清理

现成的参考实现：`article_html.rs` 里的 `TOC_JS`（浮动目录）与滚动条脚本。

---

## 四、检查清单

新增或修改动效代码时逐条过：

- [ ] 所有 `setTimeout` / `setInterval` 有对应的 `clear`
- [ ] 所有 `requestAnimationFrame` 有对应的 `cancel`，句柄存在 ref 里
- [ ] 所有 `ResizeObserver` / `IntersectionObserver` 有 `disconnect`
- [ ] 所有 `addEventListener` 有对应的 `removeEventListener`
- [ ] 重复触发的资源先清旧的再启新的
- [ ] 组件卸载时清空所有待触发的回调
- [ ] 没有动画代码被写进阅读 iframe 的 `srcDoc`
- [ ] iframe 内的监听器/观察器随文档卸载一起释放
- [ ] JS 驱动的动画检查了 `prefers-reduced-motion`

---

## 五、当前状态

本规范落地时对现有代码做了完整审计（`src/` 全部 `rAF`、定时器、观察器、监听点），发现并修复：

| 位置 | 问题 | 处理 |
|---|---|---|
| `App.tsx` 同步收尾 | `setTimeout(() => setSyncState(null), 2600)` 未持有句柄，重复同步会叠加，卸载后仍触发 | 改为 ref 持有，先清旧的再启新的，卸载时清理 |
| `App.tsx` toast | `setTimeout` 句柄未在卸载时清理 | 纳入统一卸载清理 |
| `styles.css` 隐藏窗口 | 隐藏时只关了 `backdrop-filter`，无限动画（`sync-pulse`、`loading-pulse`、`icon-spin`）仍在跑 | 新增 `animation-play-state: paused` |

审计确认无问题的部分（已逐一核对 cleanup）：

- `App.tsx`：分隔条拖拽（pointer capture 释放 + rAF 取消 + 事件移除）、快捷键监听、iframe message 监听、系统主题 `matchMedia` 监听
- `ArticleList.tsx`：`ResizeObserver`、选中行双层 rAF（两个句柄都取消）、入场动画定时器
- `ReadingPane.tsx`：iframe 内的 `ResizeObserver` / scroll / contextmenu / keydown，全部经 `cleanupRef` 释放
- `ReadingHeader.tsx`：`ResizeObserver`
- `AppMenu.tsx`：离开延迟定时器、mousedown / resize 监听
- `ContextMenu.tsx`、`FeedPane.tsx`、`SearchDialog.tsx`、`SettingsDialog.tsx`：keydown / mousedown / resize 监听
