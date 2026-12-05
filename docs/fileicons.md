# File Icons (Seti)

PandaDesk 文件列表 / 侧边栏使用的文件图标素材与映射表，位于
`crates/pandadesk-server/assets/fileicons/`，前端模块为同级目录外的
`crates/pandadesk-server/assets/fileicons.js`。

## 下载来源

- 原始 VS Code 关联清单（原样归档，未改写）：
  `https://raw.githubusercontent.com/microsoft/vscode/main/extensions/theme-seti/icons/vs-seti-icon-theme.json`
- SVG 素材：上游 Seti 项目 `jesseweed/seti-ui` 的 `icons/*.svg`，清单文件本身也注明
  图标定义来源于该仓库：
  `https://github.com/jesseweed/seti-ui/tree/master/icons`
  （原始 vscode `theme-seti` 包内只打包了 `seti.woff` 字体，不含 SVG 文件，因此 SVG 取自其署名上游。）

> 备选源（本轮未使用）：`https://github.com/PKief/vscode-material-icon-theme`。

## 目录内容

| 路径 | 说明 |
| --- | --- |
| `fileicons/seti-*.svg` | 图标 SVG 子集，文件名与映射 id 一一对应 |
| `fileicons/vs-seti-icon-theme.json` | VS Code 原始图标主题清单（归档副本） |
| `fileicons/fileicons.json` | 前端使用的精简映射表：`byExt` / `byName` / `default` / `folder` / `folderOpen` |
| `fileicons.js` | 浏览器模块，暴露 `window.PandaFileIcons` |

## 数量与体积

- SVG 图标文件：**53** 个（含 `seti-folder.svg` 与 `seti-folder-open.svg`）
- 映射条目：扩展名 **51** 条，特殊文件名 **15** 条
- SVG 总体积：**39 781 字节（约 38.8 KiB）**
- `fileicons/` 目录总体积：**100 550 字节**（含归档清单 54 732 字节、映射表 1 941 字节）
- `fileicons.js`：**3 050 字节**
- 全部素材远低于 2 MB 上限，未做裁剪。

## 映射结构

```json
{
  "byExt": { ".rs": "seti-rust", ".ts": "seti-typescript" },
  "byName": { "Cargo.toml": "seti-rust", ".gitignore": "seti-git_ignore" },
  "default": "seti-default",
  "folder": "seti-folder",
  "folderOpen": "seti-folder-open"
}
```

## 兜底图标

- 未知扩展名 / 未匹配文件名 → **`seti-default`**
- 目录（关闭态）→ `seti-folder`；目录（展开态）→ `seti-folder-open`
  （seti-ui 未提供展开态图标，`seti-folder-open.svg` 由 `seti-folder.svg` 复制生成。）

## 前端 API

```js
PandaFileIcons.forName(name, isDir, isOpen) // 返回图标 id，如 "seti-rust"
PandaFileIcons.url(name, isDir, isOpen)      // 返回 "/fileicons/<id>.svg"
PandaFileIcons.extOf(name)                   // 返回小写扩展名（含点），点文件返回 ""
```

匹配顺序：目录判定 → 精确文件名 → 小写文件名 → 扩展名 → 兜底 `seti-default`。

## 重新生成

```bash
python3 scripts/build_fileicons.py
```

脚本通过 curl 等价的 UA 请求（`PandaDesk/1.0`）重新拉取上游 SVG 与清单，并覆写
`fileicons.json` 与 `fileicons.js`。
