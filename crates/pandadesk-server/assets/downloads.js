/*!
 * PandaDesk 下载中心面板。
 * 对外契约：window.PandaDownloads.open() / window.PandaDownloads.close()。
 * 不依赖 app.js / ui-shell.js；挂载后自动注入一个 .desk-window 面板。
 */
(function () {
  'use strict';

  var root = null;
  var grid = null;
  var timers = {};   // catalog id -> poll timer
  var state = {};    // catalog id -> { job, card, timer }

  var STAGE_LABEL = {
    pending: '排队中',
    downloading: '下载中',
    verifying: '校验安装包',
    installing: '安装中…',
    creating: '创建快捷方式',
    done: '已创建快捷方式',
    error: '失败',
  };

  function h(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text != null) n.textContent = text;
    return n;
  }

  function fmtMB(bytes) {
    if (!bytes) return '0.0';
    return (bytes / 1048576).toFixed(1);
  }

  function hostOf(url) {
    try { return new URL(url).host; } catch (e) { return ''; }
  }

  function tileColor(slug) {
    var palette = ['#0a84ff', '#30d158', '#ff9f0a', '#ff375f', '#8e5af7', '#64d2ff', '#bf5af2', '#ffd60a'];
    var sum = 0;
    for (var i = 0; i < slug.length; i++) sum += slug.charCodeAt(i);
    return palette[sum % palette.length];
  }

  function ensurePanel() {
    if (root) return;
    root = document.createElement('div');
    root.id = 'dl-center';
    root.className = 'desk-window dl-window';
    root.hidden = true;
    root.style.cssText = 'left:170px;top:92px;width:920px;height:600px;';
    root.innerHTML =
      '<div class="win-titlebar dl-titlebar" data-drag="dl-center">' +
      '  <span class="lights"><i class="light red"></i><i class="light yellow"></i><i class="light green"></i></span>' +
      '  <span class="win-title">下载中心</span>' +
      '  <button class="dl-close" title="关闭">×</button>' +
      '</div>' +
      '<div class="dl-body">' +
      '  <div class="dl-head"><h2>应用下载</h2><span class="hint">真实下载到 ~/Downloads，安装完成后自动创建桌面快捷方式</span></div>' +
      '  <div class="dl-grid" id="dl-grid"></div>' +
      '</div>';
    document.body.appendChild(root);
    grid = root.querySelector('#dl-grid');

    root.querySelector('.dl-close').addEventListener('click', function () {
      root.hidden = true;
    });
    bindDrag(root, root.querySelector('.dl-titlebar'));
  }

  function bindDrag(win, bar) {
    var sx, sy, ox, oy, dragging = false;
    bar.addEventListener('pointerdown', function (e) {
      if (e.target.closest('.dl-close')) return;
      dragging = true;
      sx = e.clientX; sy = e.clientY;
      var rect = win.getBoundingClientRect();
      ox = rect.left; oy = rect.top;
      bar.setPointerCapture(e.pointerId);
    });
    bar.addEventListener('pointermove', function (e) {
      if (!dragging) return;
      win.style.left = (ox + e.clientX - sx) + 'px';
      win.style.top = (oy + e.clientY - sy) + 'px';
    });
    bar.addEventListener('pointerup', function () { dragging = false; });
  }

  function cardShell(app) {
    var card = h('div', 'dl-card');
    card.dataset.id = app.id;

    var tile = h('div', 'dl-tile');
    tile.style.background = tileColor(app.icon || app.id);
    tile.textContent = (app.name_zh || app.name).slice(0, 1);

    var info = h('div', 'dl-info');
    var name = h('div', 'dl-name', app.name_zh || app.name);
    var summary = h('div', 'dl-summary', app.summary || '');
    var meta = h('div', 'dl-meta');
    var size = h('span', 'dl-size', fmtMB(app.size_hint) + ' MB');
    var kind = h('span', 'dl-kind', app.kind === 'deb' ? 'DEB' : '压缩包');
    var src = h('span', 'dl-src', hostOf(app.url));
    meta.appendChild(size); meta.appendChild(kind); meta.appendChild(src);
    info.appendChild(name); info.appendChild(summary); info.appendChild(meta);

    var actions = h('div', 'dl-actions');
    var btn = h('button', 'dl-btn primary', '下载');
    actions.appendChild(btn);

    card.appendChild(tile); card.appendChild(info); card.appendChild(actions);
    card._btn = btn;
    card._tile = tile;
    return card;
  }

  function renderApps(apps) {
    grid.innerHTML = '';
    apps.forEach(function (app) {
      var card = cardShell(app);
      card._btn.addEventListener('click', function () { startDownload(app, card); });
      grid.appendChild(card);
      state[app.id] = { app: app, card: card, job: null, timer: null };
    });
  }

  async function loadCatalog() {
    try {
      var data = await fetch('/api/downloads/catalog').then(function (r) { return r.json(); });
      renderApps(data.apps || []);
    } catch (e) {
      grid.innerHTML = '<p class="hint">目录加载失败：' + e + '</p>';
    }
  }

  function stageBox(card) {
    var box = card.querySelector('.dl-stage');
    if (!box) {
      box = h('div', 'dl-stage');
      card.querySelector('.dl-actions').appendChild(box);
    }
    return box;
  }

  function renderProgress(card, job) {
    var box = stageBox(card);
    var pct = Math.round(job.percent || 0);
    var downloaded = fmtMB(job.bytes);
    var total = fmtMB(job.total || job.app ? job.app.size_hint : 0);
    var speed = job.speed_kbps ? (job.speed_kbps / 1024).toFixed(1) + ' MB/s' : '–';
    var label = STAGE_LABEL[job.state] || job.state;

    box.innerHTML =
      '<div class="dl-stage-row"><span class="dl-stage-label">' + label + '</span>' +
      '<span class="dl-speed">' + speed + '</span></div>' +
      '<div class="dl-bar"><i style="width:' + pct + '%"></i></div>' +
      '<div class="dl-nums">' + downloaded + ' / ' + total + ' MB · ' + pct + '%</div>';

    var cancel = box.querySelector('.dl-cancel');
    if (!cancel && job.state === 'downloading') {
      cancel = h('button', 'dl-btn ghost dl-cancel', '取消');
      box.appendChild(cancel);
      cancel.addEventListener('click', function () { cancelDownload(card); });
    }
  }

  function renderResult(card, job) {
    var d = job.desktop || {};
    var box = stageBox(card);
    var iconUrl = d.icon_url || '';
    var thumb = iconUrl
      ? '<img class="dl-thumb" src="' + iconUrl + '" alt="">'
      : '<div class="dl-thumb tile-fallback">' + (card._tile.textContent || '•') + '</div>';

    var validate = d.validate || {};
    var validateText = (validate.exit === 0 ? '通过' : '退出码 ' + validate.exit) +
      (validate.output ? ' · ' + validate.output : '');
    var launchText = d.launch_exit == null ? '未执行' : ('退出码 ' + d.launch_exit);
    var degrad = (d.degradations || []).map(function (x) { return '<li>' + x + '</li>'; }).join('');

    box.innerHTML =
      '<div class="dl-result">' +
      thumb +
      '<div class="dl-result-info">' +
      '  <div class="dl-result-name">' + (d.name || card.querySelector('.dl-name').textContent) + '</div>' +
      '  <div class="dl-result-row"><span>桌面文件</span><code>' + (d.shortcut_path || d.desktop_path || '–') + '</code></div>' +
      '  <div class="dl-result-row"><span>校验</span><code>' + validateText + '</code></div>' +
      '  <div class="dl-result-row"><span>可信标记</span><code>' + (d.trusted ? 'trusted' : '未设置') + '</code></div>' +
      '  <div class="dl-result-row"><span>启动验证</span><code>' + launchText + '</code></div>' +
      (degrad ? '<ul class="dl-degrad">' + degrad + '</ul>' : '') +
      '</div>' +
      '</div>' +
      '<div class="dl-result-actions">' +
      '  <button class="dl-btn primary dl-open-finder">在访达中显示</button>' +
      '  <button class="dl-btn ghost dl-recheck">重新加载目录</button>' +
      '</div>';

    box.querySelector('.dl-open-finder').addEventListener('click', function () {
      var target = d.shortcut_path || d.desktop_path;
      if (target) fetch('/api/open', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ path: target }),
      });
    });
    box.querySelector('.dl-recheck').addEventListener('click', loadCatalog);
  }

  function renderError(card, job) {
    var box = stageBox(card);
    var tail = (job.log_tail || []).slice(-3).join(' · ');
    box.innerHTML =
      '<div class="dl-result error">' +
      '<div class="dl-result-name">安装失败</div>' +
      '<div class="dl-result-row"><code>' + (tail || '见全量日志') + '</code></div>' +
      '</div>';
  }

  async function startDownload(app, card) {
    card._btn.disabled = true;
    try {
      var res = await fetch('/api/downloads/start', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ id: app.id }),
      }).then(function (r) { return r.json(); });
      if (!res.job) {
        card._btn.disabled = false;
        return;
      }
      var entry = state[app.id] || {};
      entry.job = res.job;
      poll(app.id);
    } catch (e) {
      card._btn.disabled = false;
    }
  }

  async function cancelDownload(card) {
    var id = card.dataset.id;
    var entry = state[id];
    if (!entry || !entry.job) return;
    await fetch('/api/downloads/cancel', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ job: entry.job }),
    });
  }

  function poll(id) {
    var entry = state[id];
    if (!entry) return;
    if (entry.timer) clearInterval(entry.timer);
    entry.timer = setInterval(async function () {
      var e = state[id];
      if (!e || !e.job) return;
      var job;
      try {
        job = await fetch('/api/downloads/job/' + e.job).then(function (r) { return r.json(); });
      } catch (err) { return; }
      e.job = e.job;
      renderProgress(e.card, job);
      if (job.done) {
        clearInterval(e.timer);
        e.timer = null;
        if (job.ok) renderResult(e.card, job);
        else renderError(e.card, job);
      }
    }, 500);
  }

  window.PandaDownloads = {
    open: function () {
      ensurePanel();
      root.hidden = false;
      root.classList.add('focused');
      loadCatalog();
    },
    close: function () {
      ensurePanel();
      root.hidden = true;
    },
  };

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', ensurePanel);
  } else {
    ensurePanel();
  }
})();
