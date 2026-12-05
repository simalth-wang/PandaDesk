// PandaDesk 访达增强 UI —— 纯原生 JS，无外部依赖。
// 暴露 window.PandaFinder = { mount(rootEl), open(path), refresh(), setView(v), sortBy(k) }
// 后端契约（并行实现，只读调用）：
//   GET  /api/fs/list?path=            -> { path, entries: [{name, dir|isDir, size, mtime}] }
//   GET  /api/fs/resolve?path=          -> { matches: [{name, dir|isDir, path}] } 或数组
//   GET  /api/fs/search?path=&q=&mode=name|content&req=  (SSE)
//        data: {"t":"batch","depth":1,"items":[...]} 递增 depth 到 4，最后 {"t":"done"}
//   POST /api/fs/cancel  { req }
//   POST /api/fs/rename { path, name }
//   POST /api/fs/trash  { paths: [...] }
//   既有：POST /api/open { path }，GET /api/file?path=

(function (global) {
  'use strict';

  var FAVORITES = [
    { label: '个人收藏', path: '~' },
    { label: '桌面', path: '~/Desktop' },
    { label: '文稿', path: '~/Documents' },
    { label: '下载', path: '~/Downloads' },
    { label: '应用程序', path: '/usr/share/applications' }
  ];

  var IMG_EXT = ['png', 'jpg', 'jpeg', 'gif', 'webp', 'svg', 'bmp', 'ico', 'tiff', 'avif'];
  var DOC_EXT = ['pdf', 'txt', 'md', 'doc', 'docx', 'rtf', 'odt', 'csv', 'json', 'rs', 'js',
    'ts', 'css', 'html', 'htm', 'yml', 'yaml', 'toml', 'ini', 'log', 'sh', 'bash', 'zsh',
    'py', 'c', 'h', 'cpp', 'hpp', 'go', 'sql', 'xml', 'lua', 'rb', 'php', 'vue', 'swift', 'kt'];

  var state = null;

  // ---------- 工具 ----------

  function esc(s) {
    return String(s == null ? '' : s).replace(/[&<>"']/g, function (c) {
      return { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c];
    });
  }

  function isDir(entry) { return !!(entry.dir || entry.isDir || entry.is_dir); }

  function extOf(name) {
    var base = String(name || '').split('/').pop();
    var i = base.lastIndexOf('.');
    return i < 0 ? '' : base.slice(i + 1).toLowerCase();
  }

  function fmtSize(n) {
    n = Number(n) || 0;
    if (n < 1024) return n + ' B';
    var units = ['KB', 'MB', 'GB', 'TB'];
    var u = -1;
    do { n /= 1024; u++; } while (n >= 1024 && u < units.length - 1);
    return n.toFixed(n >= 100 ? 0 : 1) + ' ' + units[u];
  }

  function fmtTime(m) {
    if (m == null || m === '') return '—';
    var d;
    if (typeof m === 'number') { d = new Date(m < 1e12 ? m * 1000 : m); }
    else { d = new Date(m); }
    if (isNaN(d.getTime())) return String(m);
    var pad = function (x) { return String(x).padStart(2, '0'); };
    return d.getFullYear() + '-' + pad(d.getMonth() + 1) + '-' + pad(d.getDate()) +
      ' ' + pad(d.getHours()) + ':' + pad(d.getMinutes());
  }

  function joinPath(dir, name) {
    if (!dir) return name;
    if (/^~/.test(name)) return name;
    return dir.replace(/\/$/, '') + '/' + name;
  }

  function iconUrl(name, dir) {
    if (global.PandaFileIcons && typeof global.PandaFileIcons.url === 'function') {
      return global.PandaFileIcons.url(name, dir);
    }
    return '/fileicons/' + (dir ? 'seti-folder' : 'seti-default') + '.svg';
  }

  function iconEl(entry, cls) {
    var img = document.createElement('img');
    img.className = 'pf-icon' + (cls ? ' ' + cls : '');
    img.alt = '';
    img.src = iconUrl(entry.name, isDir(entry));
    img.addEventListener('error', function onerr() {
      img.removeEventListener('error', onerr);
      img.src = '/fileicons/seti-default.svg';
    });
    return img;
  }

  function highlight(name, q) {
    var safe = esc(name);
    if (!q) return safe;
    var idx = safe.toLowerCase().indexOf(String(q).toLowerCase());
    if (idx < 0) return safe;
    return safe.slice(0, idx) + '<mark>' + safe.slice(idx, idx + q.length) + '</mark>' + safe.slice(idx + q.length);
  }

  // ---------- API ----------

  function apiGet(url) {
    return fetch(url, { credentials: 'same-origin' }).then(function (r) {
      return r.json().catch(function () { return null; }).then(function (json) {
        return { status: r.status, json: json };
      });
    });
  }

  function apiPost(url, body) {
    return fetch(url, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(body || {})
    }).then(function (r) {
      return r.json().catch(function () { return null; }).then(function (json) {
        return { status: r.status, json: json };
      });
    });
  }

  // ---------- DOM 构建 ----------

  function buildDom(rootEl) {
    var body = rootEl.querySelector('.window-body') || rootEl;
    body.innerHTML = '';
    body.classList.add('pf-body-host');

    var root = document.createElement('div');
    root.className = 'pf-root';
    root.innerHTML =
      '<div class="pf-toolbar">' +
      '  <button type="button" class="pf-tb-btn" data-act="back" title="返回" disabled>‹</button>' +
      '  <button type="button" class="pf-tb-btn" data-act="fwd" title="前进" disabled>›</button>' +
      '  <div class="pf-pathwrap">' +
      '    <input type="text" class="pf-path" spellcheck="false" autocomplete="off" placeholder="路径">' +
      '    <div class="pf-ac" hidden></div>' +
      '  </div>' +
      '  <div class="pf-searchwrap">' +
      '    <input type="text" class="pf-search" spellcheck="false" autocomplete="off" placeholder="搜索">' +
      '    <div class="pf-mode">' +
      '      <button type="button" data-mode="name" class="active">名称</button>' +
      '      <button type="button" data-mode="content">内容</button>' +
      '    </div>' +
      '  </div>' +
      '  <div class="pf-views">' +
      '    <button type="button" data-view="list" title="列表">☰</button>' +
      '    <button type="button" data-view="columns" title="分栏">▥</button>' +
      '    <button type="button" data-view="icons" title="图标">◫</button>' +
      '  </div>' +
      '  <select class="pf-sort" title="排序">' +
      '    <option value="name">名称</option>' +
      '    <option value="size">大小</option>' +
      '    <option value="mtime">修改时间</option>' +
      '  </select>' +
      '</div>' +
      '<div class="pf-body">' +
      '  <div class="pf-sidebar"><div class="pf-nav"></div></div>' +
      '  <div class="pf-main">' +
      '    <div class="pf-banner" hidden></div>' +
      '    <div class="pf-content" data-view="list"></div>' +
      '    <div class="pf-status" hidden><span class="pf-spinner"></span><span class="pf-status-text"></span></div>' +
      '  </div>' +
      '</div>' +
      '<div class="pf-goto-mask" hidden>' +
      '  <div class="pf-goto-card">' +
      '    <div class="pf-goto-title">前往文件夹</div>' +
      '    <input type="text" class="pf-goto-input" spellcheck="false" autocomplete="off">' +
      '    <div class="pf-goto-actions">' +
      '      <button type="button" class="pf-btn" data-act="goto-cancel">取消</button>' +
      '      <button type="button" class="pf-btn primary" data-act="goto-go">前往</button>' +
      '    </div>' +
      '  </div>' +
      '</div>' +
      '<div class="pf-toast" hidden></div>';

    body.appendChild(root);

    var nav = root.querySelector('.pf-nav');
    FAVORITES.forEach(function (f) {
      var b = document.createElement('button');
      b.type = 'button';
      b.dataset.path = f.path;
      b.textContent = f.label;
      nav.appendChild(b);
    });

    return root;
  }

  // ---------- 状态与渲染 ----------

  function initState(rootEl, root) {
    state = {
      rootEl: rootEl,
      root: root,
      cwd: '~',
      entries: [],
      history: [],
      forward: [],
      view: 'list',
      sort: 'name',
      search: { q: '', mode: 'name', req: null, es: null, items: [], done: false, active: false },
      selected: null,
      colStack: [],
      banner: null,
      sidebarActive: null
    };
    bindEvents(root);
  }

  function els() {
    return {
      root: state.root,
      path: state.root.querySelector('.pf-path'),
      ac: state.root.querySelector('.pf-ac'),
      search: state.root.querySelector('.pf-search'),
      sort: state.root.querySelector('.pf-sort'),
      content: state.root.querySelector('.pf-content'),
      banner: state.root.querySelector('.pf-banner'),
      status: state.root.querySelector('.pf-status'),
      statusText: state.root.querySelector('.pf-status-text'),
      gotoMask: state.root.querySelector('.pf-goto-mask'),
      gotoInput: state.root.querySelector('.pf-goto-input'),
      toast: state.root.querySelector('.pf-toast'),
      nav: state.root.querySelector('.pf-nav')
    };
  }

  function toast(msg) {
    var e = els();
    e.toast.textContent = msg;
    e.toast.hidden = false;
    clearTimeout(state._toastTimer);
    state._toastTimer = setTimeout(function () { e.toast.hidden = true; }, 2200);
  }

  function showBanner(message, attemptedPath) {
    var e = els();
    state.banner = { message: message, path: attemptedPath };
    e.banner.innerHTML = '<span class="pf-banner-icon">⚠</span><span>' + esc(message) + '</span>';
    e.banner.hidden = false;
  }

  function hideBanner() {
    var e = els();
    e.banner.hidden = true;
    state.banner = null;
  }

  function sortEntries(list) {
    var arr = list.slice();
    var k = state.sort;
    arr.sort(function (a, b) {
      var da = isDir(a), db = isDir(b);
      if (da !== db) return da ? -1 : 1;
      if (k === 'size') return (Number(b.size) || 0) - (Number(a.size) || 0);
      if (k === 'mtime') return (Number(b.mtime) || 0) - (Number(a.mtime) || 0);
      return String(a.name).localeCompare(String(b.name), 'zh-Hans-CN');
    });
    return arr;
  }

  function renderSidebar() {
    var e = els();
    e.nav.querySelectorAll('button').forEach(function (b) {
      b.classList.toggle('active', b.dataset.path === state.cwd);
    });
  }

  function renderPathInput() {
    els().path.value = state.cwd;
  }

  function entryFull(entry) {
    return entry.path || joinPath(state.cwd, entry.name);
  }

  function relPath(entry) {
    if (entry.rel) return entry.rel;
    var full = entry.path;
    if (!full) return entry.name;
    var base = state.cwd;
    if (base && full.indexOf(base) === 0) {
      var rel = full.slice(base.length).replace(/^\/+/, '');
      return rel || entry.name;
    }
    return full;
  }

  function rowData(entry) {
    return {
      name: entry.name,
      dir: isDir(entry),
      size: entry.size,
      mtime: entry.mtime,
      path: entryFull(entry),
      rel: relPath(entry),
      snippet: entry.snippet || ''
    };
  }

  // ----- 列表视图 -----

  function renderList() {
    var e = els();
    var list = sortEntries(state.entries);
    e.content.dataset.view = 'list';
    if (!list.length) {
      e.content.innerHTML = '<div class="pf-empty">空文件夹</div>';
      return;
    }
    var thead =
      '<div class="pf-row pf-head">' +
      '  <span class="pf-c-name" data-sort="name">名称</span>' +
      '  <span class="pf-c-size" data-sort="size">大小</span>' +
      '  <span class="pf-c-time" data-sort="mtime">修改时间</span>' +
      '</div>';
    var rows = list.map(function (entry) {
      var d = rowData(entry);
      return '<div class="pf-row" data-name="' + esc(d.name) + '" data-dir="' + d.dir + '" data-path="' + esc(d.path) + '">' +
        '<span class="pf-c-name"><span class="pf-ic"></span><span class="pf-txt">' + esc(d.name) + '</span></span>' +
        '<span class="pf-c-size">' + (d.dir ? '—' : fmtSize(d.size)) + '</span>' +
        '<span class="pf-c-time">' + fmtTime(d.mtime) + '</span>' +
        '</div>';
    }).join('');
    e.content.innerHTML = thead + rows;

    e.content.querySelectorAll('.pf-row[data-name]').forEach(function (row) {
      var entry = list.find(function (x) { return x.name === row.dataset.name; });
      row.querySelector('.pf-ic').appendChild(iconEl(entry));
      attachRowEvents(row, entry);
    });
    e.content.querySelectorAll('.pf-head [data-sort]').forEach(function (th) {
      th.addEventListener('click', function () { sortBy(th.dataset.sort); });
    });
  }

  // ----- 分栏视图（Miller columns）-----

  function renderColumns() {
    var e = els();
    e.content.dataset.view = 'columns';
    if (!state.colStack.length) {
      state.colStack = [{ dir: state.cwd, entries: state.entries, selected: null }];
    }
    var html = state.colStack.map(function (col, ci) {
      var rows = sortEntries(col.entries).map(function (entry) {
        var active = col.selected === entry.name;
        return '<div class="pf-col-row' + (active ? ' active' : '') + '" data-ci="' + ci + '" data-name="' + esc(entry.name) + '" data-dir="' + isDir(entry) + '">' +
          '<span class="pf-ic"></span><span class="pf-txt">' + esc(entry.name) + '</span>' +
          (isDir(entry) ? '<span class="pf-chevron">›</span>' : '') +
          '</div>';
      }).join('');
      return '<div class="pf-col" data-ci="' + ci + '">' + (rows || '<div class="pf-col-empty">空</div>') + '</div>';
    }).join('');
    e.content.innerHTML = '<div class="pf-cols">' + html + '</div>';

    e.content.querySelectorAll('.pf-col').forEach(function (col) {
      var ci = Number(col.dataset.ci);
      col.querySelectorAll('.pf-col-row').forEach(function (row) {
        var entry = state.colStack[ci].entries.find(function (x) { return x.name === row.dataset.name; });
        row.querySelector('.pf-ic').appendChild(iconEl(entry));
        row.addEventListener('click', function () { onColumnPick(ci, entry); });
        row.addEventListener('dblclick', function () { activateEntry(entry); });
        row.addEventListener('contextmenu', function (ev) { openContextMenu(ev, entry); });
      });
    });
  }

  function onColumnPick(ci, entry) {
    var col = state.colStack[ci];
    col.selected = entry.name;
    if (isDir(entry)) {
      state.colStack = state.colStack.slice(0, ci + 1);
      var full = entry.path || joinPath(col.dir, entry.name);
      apiGet('/api/fs/list?path=' + encodeURIComponent(full)).then(function (res) {
        if (res.status >= 400 || !res.json) { state.colStack.push({ dir: full, entries: [], selected: null }); renderColumns(); return; }
        state.colStack.push({ dir: full, entries: res.json.entries || [], selected: null });
        renderColumns();
      });
    } else {
      state.colStack = state.colStack.slice(0, ci + 1);
      renderColumns();
    }
  }

  // ----- 图标视图 -----

  function renderIcons() {
    var e = els();
    var list = sortEntries(state.entries);
    e.content.dataset.view = 'icons';
    if (!list.length) { e.content.innerHTML = '<div class="pf-empty">空文件夹</div>'; return; }
    e.content.innerHTML = list.map(function (entry) {
      var d = rowData(entry);
      return '<div class="pf-icon-item" data-name="' + esc(d.name) + '" data-dir="' + d.dir + '" data-path="' + esc(d.path) + '">' +
        '<span class="pf-ic"></span><span class="pf-txt">' + esc(d.name) + '</span></div>';
    }).join('');
    e.content.querySelectorAll('.pf-icon-item').forEach(function (item) {
      var entry = list.find(function (x) { return x.name === item.dataset.name; });
      item.querySelector('.pf-ic').appendChild(iconEl(entry));
      attachRowEvents(item, entry);
    });
  }

  function render() {
    renderSidebar();
    renderPathInput();
    var e = els();
    e.root.querySelectorAll('.pf-views [data-view]').forEach(function (b) {
      b.classList.toggle('active', b.dataset.view === state.view);
    });
    e.sort.value = state.sort;
    if (state.view === 'columns') renderColumns();
    else if (state.view === 'icons') renderIcons();
    else renderList();
  }

  // ---------- 导航 ----------

  function loadDir(path, opts) {
    opts = opts || {};
    cancelSearch();
    hideBanner();
    var e = els();
    e.content.innerHTML = '<div class="pf-empty pf-loading">正在读取…</div>';
    apiGet('/api/fs/list?path=' + encodeURIComponent(path)).then(function (res) {
      if (res.status === 400 || res.status === 403 || res.status === 404 || res.status === 500) {
        showBanner('无法打开文件夹 “' + path + '”，因为找不到该项目。', path);
        e.content.innerHTML = '';
        return;
      }
      if (!res.json) { showBanner('无法打开文件夹 “' + path + '”。', path); e.content.innerHTML = ''; return; }
      state.cwd = res.json.path || path;
      state.entries = res.json.entries || [];
      state.colStack = [];
      state.selected = null;
      if (opts.push !== false) {
        state.history.push(path);
        state.forward = [];
      }
      updateNavButtons();
      render();
    }).catch(function () {
      showBanner('无法打开文件夹 “' + path + '”，因为找不到该项目。', path);
    });
  }

  function updateNavButtons() {
    var e = els();
    e.root.querySelector('[data-act="back"]').disabled = !state.history.length;
    e.root.querySelector('[data-act="fwd"]').disabled = !state.forward.length;
  }

  function open(path) { loadDir(path, { push: true }); }

  function refresh() { loadDir(state.cwd, { push: false }); }

  function setView(v) {
    if (['list', 'columns', 'icons'].indexOf(v) < 0) return;
    state.view = v;
    render();
  }

  function sortBy(k) {
    if (['name', 'size', 'mtime'].indexOf(k) < 0) return;
    state.sort = k;
    render();
  }

  function goParent() {
    if (state.cwd === '~' || state.cwd === '/') return;
    var p = state.cwd.replace(/\/$/, '').split('/');
    p.pop();
    var parent = p.join('/') || '/';
    open(parent);
  }

  function goBack() {
    if (!state.history.length) return;
    var cur = state.history.pop();
    state.forward.push(cur);
    var prev = state.history[state.history.length - 1] || '~';
    loadDir(prev, { push: false });
  }

  function goForward() {
    if (!state.forward.length) return;
    var next = state.forward.pop();
    state.history.push(next);
    loadDir(next, { push: false });
  }

  // ---------- 路径自动补全 ----------

  function bindPathInput() {
    var e = els();
    var debounceTimer = null;

    e.path.addEventListener('input', function () {
      clearTimeout(debounceTimer);
      var val = e.path.value;
      if (!val) { closeAc(); return; }
      debounceTimer = setTimeout(function () {
        apiGet('/api/fs/resolve?path=' + encodeURIComponent(val)).then(function (res) {
          var matches = normalizeMatches(res.json, res.json && res.json.dir);
          showAc(matches);
        });
      }, 150);
    });

    e.path.addEventListener('keydown', function (ev) {
      if (ev.key === 'Enter') {
        closeAc();
        open(e.path.value.trim());
      } else if (ev.key === 'Tab') {
        ev.preventDefault();
        var matches = normalizeMatches(currentAcJson());
        if (matches.length) {
          var m = matches[0];
          var val = m.path || joinPath(parentOf(e.path.value), m.name);
          e.path.value = val + (m.dir ? '/' : '');
          closeAc();
        }
      } else if (ev.key === 'Escape') {
        closeAc();
        e.path.blur();
      }
    });

    e.path.addEventListener('blur', function () { setTimeout(closeAc, 120); });
  }

  function parentOf(p) {
    var s = String(p || '').replace(/\/$/, '');
    var i = s.lastIndexOf('/');
    return i <= 0 ? '/' : s.slice(0, i);
  }

  function currentAcJson() {
    var e = els();
    try { return JSON.parse(e.ac.dataset.json || 'null'); } catch (err) { return null; }
  }

  function normalizeMatches(json, baseDir) {
    if (!json) return [];
    var arr = Array.isArray(json) ? json : (json.matches || []);
    return arr.map(function (m) {
      if (typeof m === 'string') return { name: m, dir: false, path: m };
      var dir = isDir(m);
      var path = m.path || joinPath(baseDir || parentOf(currentAcInput()), m.name);
        var pathEl = root.querySelector('.pf-path');
  if (pathEl) {
    pathEl.addEventListener('focus', function () { pathEl.select(); });
    pathEl.addEventListener('click', function () {
      setTimeout(function () {
        var end = pathEl.value.length;
        try { pathEl.setSelectionRange(end, end); } catch (e) { /* ignore */ }
      }, 0);
    });
  }
return { name: m.name, dir: dir, path: path };
    });
  }

  function currentAcInput() {
    var e = els();
    return e.path ? e.path.value : '';
  }

  function showAc(matches) {
    var e = els();
    if (!matches.length) { closeAc(); return; }
    e.ac.dataset.json = JSON.stringify(matches);
    e.ac.innerHTML = matches.slice(0, 12).map(function (m) {
      return '<div class="pf-ac-item" data-path="' + esc(m.path) + '" data-dir="' + m.dir + '">' +
        '<span class="pf-ic"></span><span class="pf-txt">' + esc(m.name) + '</span></div>';
    }).join('');
    e.ac.hidden = false;
    e.ac.querySelectorAll('.pf-ac-item').forEach(function (it) {
      var m = matches.find(function (x) { return x.path === it.dataset.path; });
      it.querySelector('.pf-ic').appendChild(iconEl(m));
      it.addEventListener('mousedown', function (ev) {
        ev.preventDefault();
        e.path.value = m.path + (m.dir ? '/' : '');
        closeAc();
        open(m.path);
      });
    });
  }

  function closeAc() {
    var e = els();
    e.ac.hidden = true;
    e.ac.dataset.json = '';
  }

  // ---------- 搜索（SSE 懒流式）----------

  function cancelSearch() {
    var s = state.search;
    if (s.req) {
      apiPost('/api/fs/cancel', { req: s.req }).catch(function () {});
    }
    if (s.es) { try { s.es.close(); } catch (err) {} }
    s.req = null;
    s.es = null;
    s.items = [];
    s.done = false;
    s.active = false;
  }

  function startSearch(q, mode) {
    cancelSearch();
    var s = state.search;
    s.q = q; s.mode = mode;
    if (!q) { render(); return; }

    var req = (global.crypto && crypto.randomUUID) ? crypto.randomUUID() : 'req-' + Date.now() + '-' + Math.random().toString(16).slice(2);
    s.req = req;
    s.active = true;
    s.items = [];
    s.done = false;

    var url = '/api/fs/search?path=' + encodeURIComponent(state.cwd) +
      '&q=' + encodeURIComponent(q) + '&mode=' + encodeURIComponent(mode) + '&req=' + encodeURIComponent(req);
    var es = new EventSource(url);
    s.es = es;

    var e = els();
    e.content.innerHTML = '';
    e.status.hidden = false;
    e.statusText.textContent = '正在搜索… 深层目录';

    es.onmessage = function (ev) {
      var msg;
      try { msg = JSON.parse(ev.data); } catch (err) { return; }
      if (msg.t === 'batch') {
        (msg.items || []).forEach(function (it) { s.items.push(it); });
        renderSearchResults();
      } else if (msg.t === 'done') {
        s.done = true;
        s.active = false;
        e.status.hidden = true;
        es.close();
      }
    };
    es.onerror = function () {
      s.active = false;
      e.status.hidden = true;
      try { es.close(); } catch (err) {}
    };
  }

  function groupSearchItems(items) {
    var groups = { dirs: [], images: [], docs: [], other: [] };
    items.forEach(function (it) {
      if (isDir(it)) groups.dirs.push(it);
      else {
        var ext = extOf(it.name);
        if (IMG_EXT.indexOf(ext) >= 0) groups.images.push(it);
        else if (DOC_EXT.indexOf(ext) >= 0) groups.docs.push(it);
        else groups.other.push(it);
      }
    });
    return groups;
  }

  function renderSearchResults() {
    var s = state.search;
    var e = els();
    e.content.dataset.view = 'search';
    var groups = groupSearchItems(s.items);
    var q = s.q;

    function section(title, list) {
      if (!list.length) return '';
      var rows = list.map(function (it) {
        var d = rowData(it);
        var snippet = d.snippet ? '<span class="pf-snippet">' + esc(d.snippet) + '</span>' : '';
        return '<div class="pf-row pf-search-row" data-name="' + esc(d.name) + '" data-dir="' + d.dir + '" data-path="' + esc(d.path) + '">' +
          '<span class="pf-c-name"><span class="pf-ic"></span><span class="pf-txt">' + highlight(d.name, q) + '</span>' +
          '<span class="pf-rel">' + esc(d.rel) + '</span>' + snippet + '</span>' +
          '<span class="pf-c-size">' + (d.dir ? '—' : fmtSize(d.size)) + '</span>' +
          '<span class="pf-c-time">' + fmtTime(d.mtime) + '</span></div>';
      }).join('');
      return '<div class="pf-group"><div class="pf-group-title">' + esc(title) + ' (' + list.length + ')</div>' + rows + '</div>';
    }

    e.content.innerHTML = section('文件夹', groups.dirs) + section('文档', groups.docs) +
      section('图片', groups.images) + section('其它', groups.other);

    e.content.querySelectorAll('.pf-search-row').forEach(function (row) {
      var it = s.items.find(function (x) { return entryFull(x) === row.dataset.path; });
      row.querySelector('.pf-ic').appendChild(iconEl(it));
      attachRowEvents(row, it);
    });
  }

  function bindSearch() {
    var e = els();
    var timer = null;
    e.search.addEventListener('input', function () {
      clearTimeout(timer);
      var q = e.search.value.trim();
      timer = setTimeout(function () { startSearch(q, state.search.mode); }, 60);
    });
    e.search.addEventListener('keydown', function (ev) {
      if (ev.key === 'Escape') {
        e.search.value = '';
        cancelSearch();
        render();
      }
    });
    e.root.querySelectorAll('.pf-mode [data-mode]').forEach(function (b) {
      b.addEventListener('click', function () {
        e.root.querySelectorAll('.pf-mode [data-mode]').forEach(function (x) { x.classList.toggle('active', x === b); });
        state.search.mode = b.dataset.mode;
        if (e.search.value.trim()) startSearch(e.search.value.trim(), state.search.mode);
      });
    });
  }

  // ---------- 行操作 ----------

  function attachRowEvents(row, entry) {
    row.addEventListener('dblclick', function () { activateEntry(entry); });
    row.addEventListener('click', function () {
      state.selected = entry;
      state.root.querySelectorAll('.pf-row, .pf-icon-item').forEach(function (r) { r.classList.remove('selected'); });
      row.classList.add('selected');
    });
    row.addEventListener('contextmenu', function (ev) { openContextMenu(ev, entry); });
  }

  function activateEntry(entry) {
    if (isDir(entry)) { open(entry.path || joinPath(state.cwd, entry.name)); return; }
    var full = entry.path || joinPath(state.cwd, entry.name);
    apiPost('/api/open', { path: full }).then(function (res) {
      if (res.status >= 400) { global.open('/api/file?path=' + encodeURIComponent(full), '_blank'); }
    }).catch(function () {
      global.open('/api/file?path=' + encodeURIComponent(full), '_blank');
    });
  }

  function renameEntry(entry) {
    var row = state.root.querySelector('.pf-row[data-name="' + CSS.escape(entry.name) + '"], .pf-icon-item[data-name="' + CSS.escape(entry.name) + '"]');
    if (!row) return;
    var txt = row.querySelector('.pf-txt');
    if (!txt || row.querySelector('.pf-rename-input')) return;
    var oldName = entry.name;
    var input = document.createElement('input');
    input.type = 'text';
    input.className = 'pf-rename-input';
    input.value = oldName;
    var base = oldName;
    var dot = base.lastIndexOf('.');
    if (dot > 0) input.setSelectionRange(0, dot); else input.select();
    txt.innerHTML = '';
    txt.appendChild(input);
    input.focus();

    function commit() {
      var newName = input.value.trim();
      if (!newName || newName === oldName) { render(); return; }
      var full = entry.path || joinPath(state.cwd, entry.name);
      apiPost('/api/fs/rename', { path: full, name: newName }).then(function (res) {
        if (res.status >= 400) { toast('重命名失败：' + (res.json && res.json.error || res.status)); render(); return; }
        refresh();
      }).catch(function () { toast('重命名失败'); render(); });
    }

    input.addEventListener('keydown', function (ev) {
      ev.stopPropagation();
      if (ev.key === 'Enter') commit();
      else if (ev.key === 'Escape') render();
    });
    input.addEventListener('blur', commit);
  }

  function trashEntries(entries) {
    if (!entries.length) return;
    var paths = entries.map(function (x) { return x.path || joinPath(state.cwd, x.name); });
    apiPost('/api/fs/trash', { paths: paths }).then(function (res) {
      if (res.status >= 400) { toast('移到废纸篓失败'); return; }
      toast('已移到废纸篓');
      refresh();
    }).catch(function () { toast('移到废纸篓失败'); });
  }

  function openContextMenu(ev, entry) {
    ev.preventDefault();
    ev.stopPropagation();
    state.selected = entry;
    var full = entry.path || joinPath(state.cwd, entry.name);
    var menu = document.createElement('div');
    menu.className = 'pf-menu';
    menu.style.left = Math.min(ev.clientX, innerWidth - 200) + 'px';
    menu.style.top = Math.min(ev.clientY, innerHeight - 180) + 'px';

    var items = [
      { label: '打开', run: function () { activateEntry(entry); } },
      { label: '重命名', run: function () { renameEntry(entry); } },
      { sep: true },
      { label: '移到废纸篓', run: function () { trashEntries([entry]); } },
      { label: '拷贝路径', run: function () { navigator.clipboard && navigator.clipboard.writeText(full); toast('已拷贝路径'); } }
    ];
    items.forEach(function (it) {
      if (it.sep) { menu.appendChild(document.createElement('hr')); return; }
      var b = document.createElement('button');
      b.type = 'button';
      b.textContent = it.label;
      b.addEventListener('click', function () { menu.remove(); it.run(); });
      menu.appendChild(b);
    });
    document.body.appendChild(menu);
    setTimeout(function () {
      document.addEventListener('pointerdown', function off() { menu.remove(); document.removeEventListener('pointerdown', off); });
    });
  }

  // ---------- 前往文件夹面板 ----------

  function openGoto() {
    var e = els();
    e.gotoInput.value = state.cwd;
    e.gotoMask.hidden = false;
    setTimeout(function () { e.gotoInput.focus(); e.gotoInput.select(); }, 30);
  }

  function closeGoto() { els().gotoMask.hidden = true; }

  function bindGoto() {
    var e = els();
    e.root.querySelector('[data-act="goto-go"]').addEventListener('click', function () {
      var v = e.gotoInput.value.trim();
      closeGoto();
      if (v) open(v);
    });
    e.root.querySelector('[data-act="goto-cancel"]').addEventListener('click', closeGoto);
    e.gotoMask.addEventListener('mousedown', function (ev) { if (ev.target === e.gotoMask) closeGoto(); });
    e.gotoInput.addEventListener('keydown', function (ev) {
      if (ev.key === 'Enter') { closeGoto(); open(e.gotoInput.value.trim()); }
      else if (ev.key === 'Escape') closeGoto();
    });
  }

  // ---------- 事件绑定 ----------

  function bindEvents(root) {
    bindPathInput();
    bindSearch();
    bindGoto();

    root.querySelector('[data-act="back"]').addEventListener('click', goBack);
    root.querySelector('[data-act="fwd"]').addEventListener('click', goForward);

    root.querySelectorAll('.pf-views [data-view]').forEach(function (b) {
      b.addEventListener('click', function () { setView(b.dataset.view); });
    });
    els().sort.addEventListener('change', function () { sortBy(els().sort.value); });

    els().nav.addEventListener('click', function (ev) {
      var b = ev.target.closest('button[data-path]');
      if (b) open(b.dataset.path);
    });

    root.addEventListener('keydown', function (ev) {
      var mod = ev.metaKey || ev.ctrlKey;
      if (mod && ev.shiftKey && ev.key.toLowerCase() === 'g') { ev.preventDefault(); openGoto(); return; }
      if (mod && ev.key === 'ArrowUp') { ev.preventDefault(); goParent(); return; }
      if (mod && ev.key === 'Backspace') {
        ev.preventDefault();
        if (state.selected) trashEntries([state.selected]);
        return;
      }
      if (ev.key === 'Enter' && state.selected && !(ev.target && ev.target.closest('.pf-rename-input'))) {
        var tag = (ev.target.tagName || '').toLowerCase();
        if (tag !== 'input' && tag !== 'select') { ev.preventDefault(); renameEntry(state.selected); }
      }
      if (ev.key === 'Escape') {
        var e = els();
        if (!e.gotoMask.hidden) { closeGoto(); return; }
        if (e.search.value) { e.search.value = ''; cancelSearch(); render(); }
      }
    });

    root.addEventListener('pointerdown', function () {
      state.root.querySelectorAll('.pf-row, .pf-icon-item, .pf-col-row').forEach(function (r) { r.classList.remove('selected'); });
    });
  }

  // ---------- 公开 API ----------

  function mount(rootEl) {
    if (!rootEl) return;
    var root = buildDom(rootEl);
    initState(rootEl, root);
    loadDir('~', { push: true });
  }

  global.PandaFinder = {
    mount: mount,
    open: open,
    refresh: refresh,
    setView: setView,
    sortBy: sortBy
  };
})(window);
