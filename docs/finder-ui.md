# 访达增强 UI（PandaFinder）

把 `#finder` 窗口里原有的简陋网格替换为自包含的原生 JS 模块：工具栏、路径补全、SSE 懒搜索、列表 / 分栏 / 图标三视图、行内重命名、废纸篓、右键菜单、macOS 式错误提示条。**本轮未改动 `app.js`**，接线步骤见下文。

## 文件清单

| 文件 | 说明 |
| --- | --- |
| `crates/pandadesk-server/assets/finder.js` | 模块本体，纯原生 JS，零外部依赖 |
| `crates/pandadesk-server/assets/finder.css` | macOS Sonoma 风格，浅 / 深双主题 |
| `scripts/finder_selftest.py` | CDP 自检（只读连接现有服务，不重启、不杀进程） |
| `docs/finder-selftest.log` | 最近一次自检输出 |

## 公开 API

```js
window.PandaFinder = {
  mount(rootEl),   // 挂载到 #finder 窗口元素，内部重建工具栏 / 侧栏 / 内容区
  open(path),      // 打开路径（支持 ~、~/Desktop、绝对路径）
  refresh(),       // 重读当前目录
  setView(v),      // 'list' | 'columns' | 'icons'
  sortBy(k)        // 'name' | 'size' | 'mtime'
};
```

## 接线步骤（待 app.js / index.html 落地）

### 1. `index.html`：引入静态资源

在现有 `<link rel="stylesheet" href="/ui-shell.css">` 后加：

```html
<link rel="stylesheet" href="/finder.css">
```

在 `<script src="/ui-shell.js"></script>` 前加（`fileicons.js` 是图标依赖，先于 `finder.js`）：

```html
<script src="/fileicons.js"></script>
<script src="/finder.js"></script>
```

> 静态资源路由：`serve.rs` 目前用 `include_str!` / `include_bytes!` 显式挂载，需确保 `/finder.js`、`/finder.css`、`/fileicons/*.svg` 可被访问（并行后端负责补路由或静态目录挂载）。

### 2. `app.js`：`openFinder()` 改为挂载模块

现有 `openFinder()`（约 2003 行）里的 `loadFinder('~', '个人收藏')` 替换为模块挂载；旧的 `loadFinder()` 网格逻辑可保留不再调用，或后续删除：

```js
function openFinder() {
  revealWindow(finderEl);
  finderEl.style.zIndex = ++domZ;
  setMenuBar('访达');
  bounceDock('finder');
  if (!finderEl.dataset.loaded) {
    finderEl.dataset.loaded = '1';
    PandaFinder.mount(finderEl);
  } else {
    PandaFinder.refresh();
  }
}
```

`index.html` 里 `#finder` 窗口内旧的 `<aside><nav>…</nav></aside>` 与 `<section>` 网格节点会被 `mount()` 整体重建，无需手工删除；`#finder-grid`、`#finder-title`、`#finder-path` 等旧节点在挂载后不再被引用。

## 功能与快捷键

### 工具栏（高 52px）

- **返回 / 前进**：历史栈两端按钮，空栈自动置灰。
- **路径输入框**：可直接输 `/usr/share/applications`、`~/Desktop`，回车直达；输入停顿 150ms 调 `GET /api/fs/resolve` 出内联补全下拉；`Tab` 取第一个匹配，目录自动补 `/`；`Esc` 关闭下拉并失焦。
- **⌘⇧G**：弹出居中毛玻璃「前往文件夹」卡片，输入路径后「前往」/ 回车跳转，「取消」/ `Esc` / 点遮罩关闭。
- **搜索框**：输入即搜（60ms 防抖），`名称 / 内容` 分段切换；`Esc` 清空搜索并回到目录视图。
- **视图切换**：列表 / 分栏 / 图标三态按钮。
- **排序下拉**：名称 / 大小 / 修改时间。

### 懒搜索流式（SSE）

- 每次搜索生成 `req = crypto.randomUUID()`（无 `crypto` 环境降级为时间戳随机串）。
- `EventSource` 消费 `GET /api/fs/search?path=&q=&mode=&req=`：`depth:1` 批次立刻渲染，状态栏显示「正在搜索… 深层目录」转圈；后续 depth 批次追加。
- 结果按 **文件夹 / 文档 / 图片 / 其它** 分组；命中词用 `<mark>` 高亮；条目下方显示相对路径。
- 新搜索开始前先 `POST /api/fs/cancel { req }` 取消上一个请求，并 `close()` 旧 `EventSource`。

### 三种视图

| 视图 | 行为 |
| --- | --- |
| 列表 | 多列：名称 / 大小 / 修改时间；点表头切换排序；行高 28px |
| 分栏 | Miller columns：中栏为子项预览，点目录向右展开一栏，点文件选中 |
| 图标 | 大图标网格 + 名称，双击进目录 |

图标统一走 `window.PandaFileIcons.url(name, isDir)`；`<img>` 加载失败回退 `/fileicons/seti-default.svg`。`PandaFileIcons` 未注入时，文件回退 `seti-default`、目录回退 `seti-folder`。

### 键盘与操作

| 操作 | 行为 |
| --- | --- |
| 双击目录 | 进入目录 |
| 双击文件 | `POST /api/open { path }`；失败降级 `GET /api/file?path=` 在新窗口打开 |
| `⌘↑` | 上级目录 |
| 回车（选中条目） | 进入行内重命名编辑；提交 `POST /api/fs/rename { path, name }`，失败 toast 提示 |
| `⌘⌫` | `POST /api/fs/trash { paths: [...] }` 移到废纸篓 |
| 右键 | 菜单：打开 / 重命名 / 移到废纸篓 / 拷贝路径 |

### 非法路径提示

`/api/fs/list` 返回 400 / 403 / 404 时，内容区上方显示 macOS 式内联提示条：

> ⚠ 无法打开文件夹 “xxx”，因为找不到该项目。

提示条保留当前路径，不跳转、不清空历史。

## 后端 API 契约

| 方法 | 路径 | 请求 | 响应 / 说明 |
| --- | --- | --- | --- |
| GET | `/api/fs/list?path=` | — | `{ path, entries: [{ name, is_dir, size, mtime }] }`（`mtime` 为 Unix 秒） |
| GET | `/api/fs/resolve?path=` | — | `{ path, exists, is_dir, dir, matches: [{ name, is_dir }] }`；`dir` 为父目录，用于补全拼绝对路径 |
| GET | `/api/fs/search?path=&q=&mode=name\|content&req=` | — | SSE：`data: {"t":"batch","depth":1,"items":[...]}`，条目含 `path/name/is_dir/size/mtime/kind/snippet`；depth 递增到 4，末尾 `{"t":"done","total","req"}` |
| POST | `/api/fs/cancel` | `{ req }` | 取消指定搜索请求 |
| POST | `/api/fs/rename` | `{ path, name }` | 重命名 |
| POST | `/api/fs/trash` | `{ paths: [...] }` | 移入废纸篓 |
| POST | `/api/open` | `{ path }` | 既有：用系统应用打开 |
| GET | `/api/file?path=` | — | 既有：读取文件内容 |

条目字段兼容 `dir` / `isDir` / `is_dir` 三种命名；`mtime` 接受 Unix 秒、毫秒或日期字符串。搜索条目 `path` 为绝对路径，前端按当前目录折算相对路径展示；`content` 模式命中时 `snippet` 为命中行摘要。

## 样式约定

- 工具栏 52px，侧栏 190px，行高 28px，选中色 `#0a84ff`。
- 浅色为默认变量；深色选择器 `body[data-theme='dark']` 覆盖同一组 CSS 变量，与现有主题体系一致。
- 所有模块类名前缀 `pf-`，不污染旧样式。

## 自检

```bash
python3 scripts/finder_selftest.py            # 默认 http://127.0.0.1:7788/
python3 scripts/finder_selftest.py http://127.0.0.1:7788/
```

检查项：

1. `/api/fs/list` 可访问（400/403/404 判为后端未就绪，输出 `SKIP`，不判 FAIL）；
2. `/finder.js` 可返回，`PandaFinder` 暴露 `mount/open/refresh/setView/sortBy`；
3. 挂载到 `/usr/share/applications` 后列表条目 > 20；
4. 每条条目图标 `img.src` 命中 `/fileicons/`；
5. 搜索 `code` 首屏（depth:1 批次）出结果耗时 < 150ms；
6. 三视图切换无异常。

当前记录：后端 fs API 与静态图标资源尚未在运行中的 7788 服务上线（`/api/fs/list`、`/finder.js`、`/fileicons/*.svg` 均 404），自检按契约输出 `SKIP`；待并行后端部署后重跑本脚本即可得到 PASS/FAIL 结论。脚本只读探测，不重启服务、不杀进程、不触发 `cargo build`。
