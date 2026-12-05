/* ==========================================================================
   PandaDesk UI Shell
   开机 / 登录 / 锁屏 / 关于本机 / 系统报告 / 菜单栏下拉 / 环境自证页
   对外契约：window.PandaUI = { requireLogin, setApp, openAbout, openReport,
   lock, logout, toast }；动作经 window.PandaDeskCommand 空值保护分发。
   ========================================================================== */
(function () {
  'use strict';

  var APPLE_PATH =
    'M18.71 19.5c-.83 1.24-1.71 2.45-3.05 2.47c-1.34.03-1.77-.79-3.29-.79c-1.53 0-2 .77-3.27.82c-1.31.05-2.3-1.32-3.14-2.53C4.25 17 2.94 12.45 4.7 9.39c.87-1.52 2.43-2.48 4.12-2.51c1.28-.02 2.5.87 3.29.87c.78 0 2.26-1.07 3.81-.91c.65.03 2.47.26 3.64 1.98c-.09.06-2.17 1.28-2.15 3.81c.03 3.02 2.65 4.03 2.68 4.04c-.03.07-.42 1.44-1.38 2.83M13 3.5c.73-.83 1.94-1.46 2.94-1.5c.13 1.17-.34 2.35-1.04 3.19c-.69.85-1.83 1.51-2.95 1.42c-.15-1.15.41-2.35 1.05-3.11';

  var $ = function (sel, root) { return (root || document).querySelector(sel); };
  var $$ = function (sel, root) { return Array.prototype.slice.call((root || document).querySelectorAll(sel)); };

  function esc(v) {
    return String(v == null ? '' : v).replace(/[&<>"']/g, function (c) {
      return { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c];
    });
  }

  var state = {
    appId: null,
    displayName: '访达',
    menus: null,
    wmClass: null,
    x11Id: null,
    env: null,
    envPromise: null,
    authed: false,
    loginCb: null,
    activeMenu: null
  };

  /* ------------------------------------------------------------------ */
  /* 开机序列状态机                                                        */
  /* 时间轴（默认 ≤4.2s，可被任意输入跳过）：                              */
  /*   0ms      纯黑                                                      */
  /*   120ms    logo 开始淡入（600ms，scale .94→1，ease .16,1,.3,1）       */
  /*   200ms    进度条开始 0→100%（2200ms，ease .4,0,.2,1）                */
  /*   2400ms   填充到 100%，最后 200ms 提亮                              */
  /*   2600ms   白光闪 120ms + boot 层 220ms 淡出 → 进登录                */
  /*   登录后    壁纸 1200ms 解模糊；头像 180ms / 输入框 320ms / 按钮 420ms */
  var BOOT = {
    timers: [],
    booted: false,
    skipped: false,
    justBooted: false,
    nologin: false,
    sound: true,
    reduced: false,
    ctx: null,
    logoAnim: null,
    barAnim: null,
    startedAt: 0,
    samples: {}
  };

  function later(ms, fn) {
    var id = setTimeout(function () { fn(); }, ms);
    BOOT.timers.push(id);
    return id;
  }

  function clearBootTimers() {
    BOOT.timers.forEach(function (id) { clearTimeout(id); });
    BOOT.timers = [];
  }

  function cmd(name) {
    var C = window.PandaDeskCommand || {};
    var args = Array.prototype.slice.call(arguments, 1);
    if (typeof C[name] === 'function') {
      try { C[name].apply(C, args); } catch (e) { /* noop */ }
    }
  }

  /* ------------------------------------------------------------------ */
  /* 数据：/api/env                                                      */
  /* ------------------------------------------------------------------ */
  function fetchEnv(force) {
    if (state.envPromise && !force) return state.envPromise;
    state.envPromise = fetch('/api/env')
      .then(function (r) { return r.ok ? r.json() : {}; })
      .catch(function () { return {}; })
      .then(function (data) { state.env = data || {}; return state.env; });
    return state.envPromise;
  }

  function dash(v) { return v == null || v === '' ? '—' : v; }

  function fmtGB(bytes) {
    var n = Number(bytes);
    if (!isFinite(n) || n <= 0) return '—';
    return (n / 1073741824).toFixed(0) + ' GB';
  }

  function fmtUptime(secs) {
    var n = Number(secs);
    if (!isFinite(n) || n < 0) return '—';
    var h = Math.floor(n / 3600);
    var m = Math.floor((n % 3600) / 60);
    return h + ' 小时 ' + m + ' 分';
  }

  function gpuText(env) {
    if (env.gpu_summary) return env.gpu_summary;
    if (Array.isArray(env.gpu) && env.gpu.length) {
      return env.gpu.map(function (g) { return g && g.name; }).filter(Boolean).join('、');
    }
    return '—';
  }

  function chipText(env) {
    if (!env.chip_name) return env.cpu_model ? env.cpu_model : '—';
    // 服务端已把宿主 CPU 写进括号里时不重复追加
    if (env.chip_name.indexOf('宿主') >= 0 || env.chip_name.indexOf('（') >= 0) return env.chip_name;
    return env.cpu_model ? env.chip_name + '（宿主 ' + env.cpu_model + '）' : env.chip_name;
  }

  /* ------------------------------------------------------------------ */
  /* 屏幕骨架                                                            */
  /* ------------------------------------------------------------------ */
  function appleSvg(cls) {
    return '<svg class="' + cls + '" viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d="' + APPLE_PATH + '"/></svg>';
  }

  function buildScreens() {
    var boot = $('#boot-screen');
    if (boot) {
      boot.innerHTML =
        '<div class="boot-inner">' +
        '<svg class="boot-logo" viewBox="0 0 24 24" aria-hidden="true">' +
        '<path fill="currentColor" d="' + APPLE_PATH + '"/></svg>' +
        '<div class="boot-bar" role="progressbar" aria-label="启动进度" aria-valuemin="0" aria-valuemax="100" aria-valuenow="0"><i id="boot-bar-fill"></i></div>' +
        '</div>' +
        '<div id="boot-flash" aria-hidden="true"></div>';
    }

    // 身份来自服务端配置，前端不写死任何账号
    var cachedUser = '';
    try { cachedUser = localStorage.getItem('pandadesk-user') || ''; } catch (e) { cachedUser = ''; }
    window.PD_USER = window.PD_USER || cachedUser;
    fetch('/api/config/public', { cache: 'no-store' }).then(function (r) { return r.json(); }).then(function (v) {
      var name = (v && v.auth && v.auth.username) || '';
      if (!name) return;
      window.PD_USER = name;
      try { localStorage.setItem('pandadesk-user', name); } catch (e) { /* noop */ }
      applyIdentity(name);
    }).catch(function () { /* 未初始化或离线时保持空 */ });

    function applyIdentity(name) {
      var initials = name.replace(/[^\p{L}\p{N}]/gu, '').slice(0, 2).toUpperCase() || 'PD';
      document.querySelectorAll('[data-pd-user]').forEach(function (el) { el.textContent = name; });
      document.querySelectorAll('[data-pd-initials]').forEach(function (el) { el.textContent = initials; });
      var field = document.getElementById('user-name');
      if (field && !field.dataset.touched) field.value = name;
      window.PD_USER = name;
    }

    var login = $('#login-screen');
    if (login) {
      login.innerHTML =
        '<div class="login-backdrop"></div>' +
        '<div class="login-card" id="login-card">' +
        '<div class="login-avatar"><svg class="login-glyph" viewBox="0 0 64 64" aria-hidden="true"><circle cx="32" cy="21" r="11.5" fill="#f5f5f7"/><path d="M32 35c-11.5 0-20 7.5-22 18v7h44v-7c-2-10.5-10.5-18-22-18z" fill="#f5f5f7"/></svg></div>' +
        '<div class="login-name" data-pd-user></div>' +
        '<form class="login-form" id="login-form" autocomplete="off">' +
        '<input class="login-field" id="login-pass" type="password" placeholder="密码" autocomplete="current-password">' +
        '<div class="login-error" id="login-error" hidden>用户名或密码不正确</div>' +
        '<div class="login-row"><button type="submit" class="shell-btn primary" id="login-btn">登录</button></div>' +
        '</form>' +
        '</div>';
      $('#login-form').addEventListener('submit', doLogin);
    }

    var lock = $('#lock-screen');
    if (lock) {
      lock.innerHTML =
        '<div class="login-backdrop"></div>' +
        '<div class="login-card" id="lock-card">' +
        '<div class="login-avatar"><svg class="login-glyph" viewBox="0 0 64 64" aria-hidden="true"><circle cx="32" cy="21" r="11.5" fill="#f5f5f7"/><path d="M32 35c-11.5 0-20 7.5-22 18v7h44v-7c-2-10.5-10.5-18-22-18z" fill="#f5f5f7"/></svg></div>' +
        '<div class="login-name" data-pd-user></div>' +
        '<form class="login-form" id="lock-form" autocomplete="off">' +
        '<input class="login-field" id="lock-pass" type="password" placeholder="密码" autocomplete="current-password">' +
        '<div class="login-error" id="lock-error" hidden>密码不正确</div>' +
        '<div class="login-row"><button type="submit" class="shell-btn primary" id="lock-btn">解锁</button></div>' +
        '</form>' +
        '</div>';
      $('#lock-form').addEventListener('submit', doUnlock);
    }

    var about = $('#about-panel');
    if (about) {
      about.innerHTML =
        '<div class="about-card">' +
        appleSvg('about-logo') +
        '<h2 class="about-title">MacBook Pro</h2>' +
        '<dl class="about-rows">' +
        '<div class="about-row"><dt>型号标识</dt><dd id="about-model">—</dd></div>' +
        '<div class="about-row"><dt>芯片</dt><dd id="about-chip">—</dd></div>' +
        '<div class="about-row"><dt>内存</dt><dd id="about-mem">—</dd></div>' +
        '<div class="about-row"><dt>序列号</dt><dd id="about-serial">—</dd></div>' +
        '<div class="about-row"><dt>系统版本</dt><dd>macOS 15.1 Sequoia（PandaDesk）</dd></div>' +
        '</dl>' +
        '<button class="shell-btn" id="about-more">更多信息…</button>' +
        '</div>';
      $('#about-more').addEventListener('click', function () { closePanel('#about-panel'); openReport(); });
      about.addEventListener('mousedown', function (e) { if (e.target === about) closePanel('#about-panel'); });
    }

    var report = $('#report-window');
    if (report) {
      report.innerHTML =
        '<div class="report-card">' +
        '<aside class="report-side">' +
        '<button class="report-tab active" data-tab="hardware">硬件</button>' +
        '<button class="report-tab" data-tab="network">网络</button>' +
        '<button class="report-tab" data-tab="software">软件</button>' +
        '<button class="report-tab" data-tab="storage">存储</button>' +
        '</aside>' +
        '<section class="report-body"><table class="report-table"><tbody id="report-rows"></tbody></table></section>' +
        '</div>';
      $$('.report-tab', report).forEach(function (tab) {
        tab.addEventListener('click', function () {
          $$('.report-tab', report).forEach(function (t) { t.classList.remove('active'); });
          tab.classList.add('active');
          renderReportRows(tab.dataset.tab);
        });
      });
      report.addEventListener('mousedown', function (e) { if (e.target === report) closePanel('#report-window'); });
    }
  }

  function closePanel(sel) { var el = $(sel); if (el) el.hidden = true; }

  /* ------------------------------------------------------------------ */
  /* 开机                                                                */
  /* ------------------------------------------------------------------ */
  /* ---- WebAudio 柔和「呯」：双正弦 523.25 / 783.99 Hz，指数衰减 + 低通 ---- */
  function ensureAudioCtx() {
    if (BOOT.ctx) return BOOT.ctx;
    var AC = window.AudioContext || window.webkitAudioContext;
    if (!AC) return null;
    try { BOOT.ctx = new AC(); } catch (e) { BOOT.ctx = null; }
    return BOOT.ctx;
  }

  function playChime() {
    if (!BOOT.sound) return;
    var ctx = ensureAudioCtx();
    if (!ctx) return;
    try {
      // 自动播放策略：必须等首次用户手势才 resume；挂起状态本轮静默跳过。
      if (ctx.state === 'suspended') return;
      var now = ctx.currentTime;
      var master = ctx.createGain();
      master.gain.value = 0.06;
      var lp = ctx.createBiquadFilter();
      lp.type = 'lowpass';
      lp.frequency.value = 3200;
      lp.Q.value = 0.7;
      master.connect(lp);
      lp.connect(ctx.destination);
      [523.25, 783.99].forEach(function (freq, i) {
        var osc = ctx.createOscillator();
        osc.type = 'sine';
        osc.frequency.value = freq;
        var g = ctx.createGain();
        g.gain.setValueAtTime(0, now);
        g.gain.linearRampToValueAtTime(i === 0 ? 1 : 0.55, now + 0.02);
        g.gain.exponentialRampToValueAtTime(0.0001, now + 0.6);
        osc.connect(g);
        g.connect(master);
        osc.start(now);
        osc.stop(now + 0.65);
      });
    } catch (e) { /* 失败静默 */ }
  }

  function resumeAudioOnGesture() {
    var handler = function () {
      var ctx = ensureAudioCtx();
      if (ctx && ctx.state === 'suspended') {
        ctx.resume().catch(function () {});
      }
      document.removeEventListener('pointerdown', handler);
      document.removeEventListener('keydown', handler);
      document.removeEventListener('touchstart', handler);
    };
    document.addEventListener('pointerdown', handler);
    document.addEventListener('keydown', handler);
    document.addEventListener('touchstart', handler);
  }

  function bindBootSkip() {
    var skip = function () {
      if (BOOT.booted) return;
      BOOT.skipped = true;
      finishBoot(true);
    };
    document.addEventListener('keydown', skip);
    document.addEventListener('pointerdown', skip);
    document.addEventListener('touchstart', skip);
  }

  function startBoot() {
    var boot = $('#boot-screen');
    if (!boot) { afterBoot(); return; }
    BOOT.startedAt = performance.now();
    boot.hidden = false;
    BOOT.reduced = !!(window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches);
    bindBootSkip();

    var logo = boot.querySelector('.boot-logo');
    var fill = $('#boot-bar-fill');

    // 先提交初始内联状态并强制一次回流，避免首帧绘制延迟让过渡丢帧；
    // 动画走 WAAPI，计算样式随合成帧即时更新，headless 截图确定性更好。
    if (logo) { logo.style.opacity = '0'; logo.style.transform = 'scale(0.94)'; }
    if (fill) { fill.style.width = '0'; }
    void boot.offsetWidth;

    // 无障碍：减少动态效果 → 直接终态，无动画。
    if (BOOT.reduced) { finishBoot(true); return; }

    scheduleSamples();

    if (logo && logo.animate) {
      BOOT.logoAnim = logo.animate(
        [{ opacity: 0, transform: 'scale(0.94)' },
         { opacity: 1, transform: 'scale(1)' }],
        { delay: 120, duration: 600, easing: 'cubic-bezier(0.16, 1, 0.3, 1)', fill: 'forwards' });
    } else if (logo) {
      later(120, function () { logo.classList.add('on'); });
    }

    if (fill && fill.animate) {
      BOOT.barAnim = fill.animate(
        [{ width: '0%' }, { width: '100%' }],
        { delay: 100, duration: 2200, easing: 'cubic-bezier(0.4, 0, 0.2, 1)', fill: 'forwards' });
    } else if (fill) {
      later(100, function () { fill.style.width = '100%'; });
    }

    later(2300, function () { if (fill) fill.classList.add('hot'); });
    later(2400, function () { finishBoot(false); });
  }

  /* 自检采样：在页面内按开机时钟记录五个时刻的真实状态，
     避免 CDP 往返 / 主线程阻塞造成截图与断言时刻漂移。 */
  function captureBootSample(ms) {
    var logo = document.querySelector('#boot-screen .boot-logo');
    var bar = document.querySelector('#boot-screen .boot-bar');
    var fill = $('#boot-bar-fill');
    var login = $('#login-screen');
    var bg = login && login.querySelector('.login-backdrop');
    var anim = logo && logo.getAnimations && logo.getAnimations()[0];
    BOOT.samples[ms] = {
      logoExists: !!logo,
      opacity: logo ? parseFloat(getComputedStyle(logo).opacity) : null,
      animRunning: !!(anim && anim.playState === 'running'),
      ratio: (bar && bar.clientWidth > 0 && fill) ? fill.clientWidth / bar.clientWidth : null,
      loginVisible: !!(login && !login.hidden && login.getBoundingClientRect().width > 100),
      filter: bg ? getComputedStyle(bg).filter : null
    };
  }

  function scheduleSamples() {
    [250, 900, 1900, 3000, 3600].forEach(function (ms) {
      setTimeout(function () { captureBootSample(ms); }, ms);
    });
  }

  /* 登录入场与 boot 淡出并发启动：壁纸解模糊不阻塞在淡出之后。 */
  function beginLoginIntro() {
    var el = $('#login-screen');
    if (!el) return;
    el.classList.add('boot-intro');
    void el.offsetWidth;
    requestAnimationFrame(function () {
      requestAnimationFrame(function () { el.classList.add('intro-done'); });
    });
  }

  function finishBoot(skipped) {
    if (BOOT.booted) return;
    BOOT.booted = true;
    clearBootTimers();
    var boot = $('#boot-screen');
    var fill = $('#boot-bar-fill');
    var logo = boot && boot.querySelector('.boot-logo');
    if (BOOT.logoAnim) { try { BOOT.logoAnim.cancel(); } catch (e) { /* noop */ } BOOT.logoAnim = null; }
    if (BOOT.barAnim) { try { BOOT.barAnim.cancel(); } catch (e) { /* noop */ } BOOT.barAnim = null; }
    if (logo) { logo.style.opacity = '1'; logo.style.transform = 'scale(1)'; }
    if (fill) { fill.style.width = '100%'; fill.classList.add('hot'); }
    playChime();
    beginLoginIntro();
    if (!boot) { afterBoot(); return; }
    var flash = $('#boot-flash');
    if (flash) flash.classList.add('on');
    boot.classList.add('fade');
    var fadeMs = skipped ? 120 : 220;
    later(fadeMs, function () {
      boot.hidden = true;
      boot.classList.remove('fade');
      afterBoot();
    });
  }

  function afterBoot() {
    BOOT.justBooted = true;
    if (BOOT.nologin) { showLogin(); return; }
    if (typeof state.loginCb === 'function') {
      requireLogin(state.loginCb);
    } else {
      requireLogin(function () {});
    }
  }

  /* ------------------------------------------------------------------ */
  /* 登录 / 校验 / 锁屏 / 注销                                           */
  /* ------------------------------------------------------------------ */
  function api(path, opts) {
    return fetch(path, opts).then(function (r) {
      return r.json().catch(function () { return {}; }).then(function (data) {
        return { ok: r.ok, status: r.status, data: data || {} };
      });
    }).catch(function () { return { ok: false, status: 0, data: {} }; });
  }

  function authHeaders() { return { 'content-type': 'application/json' }; }

  function requireLogin(onSuccess) {
    state.loginCb = onSuccess || state.loginCb;
    var token = null;
    try { token = localStorage.getItem('pandadesk-token'); } catch (e) { /* noop */ }
    if (token) {
      api('/api/auth/verify?token=' + encodeURIComponent(token)).then(function (v) {
        if (v.ok && v.data && v.data.ok) {
          state.authed = true;
          hideLogin();
          if (typeof state.loginCb === 'function') { state.loginCb(token); state.loginCb = null; }
        } else {
          showLogin();
        }
      });
    } else {
      showLogin();
    }
  }

  function showLogin() {
    var el = $('#login-screen');
    if (el) {
      el.hidden = false;
      if (BOOT.justBooted) {
        el.classList.add('boot-intro');
        void el.offsetWidth;
        requestAnimationFrame(function () {
          requestAnimationFrame(function () { el.classList.add('intro-done'); });
        });
      }
    }
    BOOT.justBooted = false;
    var pass = $('#login-pass');
    if (pass) { pass.value = ''; setTimeout(function () { pass.focus(); }, 60); }
  }

  function hideLogin() { var el = $('#login-screen'); if (el) el.hidden = true; }

  function showFieldError(cardId, fieldId, errId) {
    var card = $(cardId), field = $(fieldId), err = $(errId);
    if (card) {
      card.classList.remove('shake');
      void card.offsetWidth;
      card.classList.add('shake');
    }
    if (field) { field.classList.add('field-error'); field.focus(); }
    if (err) err.hidden = false;
  }

  function clearFieldError(fieldId, errId) {
    var field = $(fieldId), err = $(errId);
    if (field) field.classList.remove('field-error');
    if (err) err.hidden = true;
  }

  function doLogin(ev) {
    ev.preventDefault();
    clearFieldError('#login-pass', '#login-error');
    var pass = $('#login-pass').value;
    var btn = $('#login-btn');
    if (btn) btn.disabled = true;
    api('/api/auth/login', {
      method: 'POST',
      headers: authHeaders(),
      body: JSON.stringify({ user: window.PD_USER || '', password: pass })
    }).then(function (r) {
      if (btn) btn.disabled = false;
      if (r.ok && r.data.token) {
        try { localStorage.setItem('pandadesk-token', r.data.token); } catch (e) { /* noop */ }
        state.authed = true;
        hideLogin();
        if (typeof state.loginCb === 'function') { state.loginCb(r.data.token); state.loginCb = null; }
      } else {
        showFieldError('#login-card', '#login-pass', '#login-error');
      }
    });
  }

  function showLock() {
    var el = $('#lock-screen');
    if (el) el.hidden = false;
    var pass = $('#lock-pass');
    if (pass) { pass.value = ''; setTimeout(function () { pass.focus(); }, 60); }
  }

  function hideLock() { var el = $('#lock-screen'); if (el) el.hidden = true; }

  function doUnlock(ev) {
    ev.preventDefault();
    clearFieldError('#lock-pass', '#lock-error');
    var pass = $('#lock-pass').value;
    var btn = $('#lock-btn');
    if (btn) btn.disabled = true;
    api('/api/auth/login', {
      method: 'POST',
      headers: authHeaders(),
      body: JSON.stringify({ user: window.PD_USER || '', password: pass })
    }).then(function (r) {
      if (btn) btn.disabled = false;
      if (r.ok && r.data.token) {
        try { localStorage.setItem('pandadesk-token', r.data.token); } catch (e) { /* noop */ }
        hideLock();
      } else {
        showFieldError('#lock-card', '#lock-pass', '#lock-error');
      }
    });
  }

  function lock() { showLock(); }

  function logout() {
    var token = null;
    try { token = localStorage.getItem('pandadesk-token'); } catch (e) { /* noop */ }
    if (token) {
      api('/api/auth/logout', {
        method: 'POST',
        headers: authHeaders(),
        body: JSON.stringify({ token: token })
      });
    }
    try { localStorage.removeItem('pandadesk-token'); } catch (e) { /* noop */ }
    state.authed = false;
    hideLock();
    showLogin();
  }

  /* ------------------------------------------------------------------ */
  /* 关于本机 / 系统报告                                                  */
  /* ------------------------------------------------------------------ */
  function openAbout() {
    fetchEnv().then(function (env) {
      var model = $('#about-model'), chip = $('#about-chip'),
          mem = $('#about-mem'), serial = $('#about-serial');
      if (model) model.textContent = dash(env.product_model);
      if (chip) chip.textContent = chipText(env);
      if (mem) mem.textContent = fmtGB(env.mem_total);
      if (serial) serial.textContent = dash(env.serial);
      var el = $('#about-panel');
      if (el) el.hidden = false;
    });
  }

  var REPORT_BUILDERS = {
    hardware: function (env) {
      var cores = env.cpu_cores == null ? '—' : env.cpu_cores;
      var threads = env.cpu_threads == null ? '—' : env.cpu_threads;
      return [
        ['芯片', chipText(env)],
        ['型号标识', dash(env.product_model)],
        ['核心数', cores + ' 核 / ' + threads + ' 线程'],
        ['内存', fmtGB(env.mem_total)],
        ['GPU', gpuText(env)],
        ['序列号', dash(env.serial)]
      ];
    },
    network: function (env) {
      return [
        ['主机名', dash(env.hostname)],
        ['IP 地址', dash(env.ip)],
        ['时区', dash(env.timezone)]
      ];
    },
    software: function (env) {
      return [
        ['系统', dash(env.os)],
        ['内核', dash(env.kernel)],
        ['架构', dash(env.arch)],
        ['运行时长', fmtUptime(env.uptime_secs)]
      ];
    },
    storage: function (env) {
      var total = Number(env.disk_total), free = Number(env.disk_free);
      var pct = (isFinite(total) && total > 0 && isFinite(free))
        ? Math.max(0, Math.min(100, Math.round((total - free) / total * 100)))
        : null;
      var bar = pct == null ? '—' :
        '<div class="report-bar"><span>' + pct + '%</span>' +
        '<span class="report-bar-track"><i style="width:' + pct + '%"></i></span></div>';
      return [
        ['总容量', fmtGB(env.disk_total)],
        ['可用空间', fmtGB(env.disk_free)],
        ['已用空间', bar]
      ];
    }
  };

  function renderReportRows(tab) {
    var tbody = $('#report-rows');
    if (!tbody) return;
    fetchEnv().then(function (env) {
      var rows = (REPORT_BUILDERS[tab] || REPORT_BUILDERS.hardware)(env);
      tbody.innerHTML = rows.map(function (r) {
        return '<tr><th>' + esc(r[0]) + '</th><td>' + r[1] + '</td></tr>';
      }).join('');
    });
  }

  function openReport() {
    var el = $('#report-window');
    if (el) el.hidden = false;
    renderReportRows('hardware');
  }

  /* ------------------------------------------------------------------ */
  /* 菜单栏                                                              */
  /* ------------------------------------------------------------------ */
  function defaultTitles(appId, wmClass) {
    var key = String(appId || '') + ' ' + String(wmClass || '');
    if (/safari/i.test(key)) return ['文件', '编辑', '显示', '历史', '书签', '窗口', '帮助'];
    if (/(^|\s)code/i.test(key) || /vscode/i.test(key)) return ['文件', '编辑', '选择', '查看', '前往', '运行', '终端', '窗口', '帮助'];
    if (/xterm|terminal/i.test(key)) return ['Shell', '编辑', '显示', '窗口', '帮助'];
    if (/mousepad/i.test(key)) return ['文件', '编辑', '搜索', '查看', '文档', '帮助'];
    if (/xclock/i.test(key)) return ['文件', '编辑', '显示', '窗口', '帮助'];
    if (/xeyes|xeyes/i.test(key)) return ['文件', '编辑', '显示', '窗口', '帮助'];
    return ['文件', '编辑', '显示', '前往', '窗口', '帮助'];
  }

  function x11Items() {
    return [
      { label: '关闭窗口', action: function () { cmd('x11Op', state.x11Id, 'close'); } },
      { label: '最小化', action: function () { cmd('x11Op', state.x11Id, 'minimize'); } },
      { label: '缩放', action: function () { cmd('x11Op', state.x11Id, 'maximize'); } },
      { sep: true },
      { label: '退出', action: function () { cmd('x11Op', state.x11Id, 'close'); } }
    ];
  }

  function vscodeItems(title) {
    var id = state.x11Id;
    function k(label, shortcut, code, mods) {
      return { label: label, shortcut: shortcut, action: function () { window.PandaDeskKey && window.PandaDeskKey(id, code, mods); } };
    }
    switch (title) {
      case '文件':
        return [k('新建文件', '⌃N', 'KeyN', 1), k('打开文件…', '⌃O', 'KeyO', 1),
          { sep: true }, k('保存', '⌃S', 'KeyS', 1), k('另存为…', '⌃⇧S', 'KeyS', 5),
          { sep: true }, { label: '关闭编辑器', shortcut: '⌃W', action: function () { window.PandaDeskKey && window.PandaDeskKey(id, 'KeyW', 1); } },
          { sep: true }, { label: '最小化窗口', action: function () { cmd('x11Op', id, 'minimize'); } },
          { label: '退出 Code', action: function () { cmd('x11Op', id, 'close'); } }];
      case '编辑':
        return [k('撤销', '⌃Z', 'KeyZ', 1), k('重做', '⌃Y', 'KeyY', 1), { sep: true },
          k('剪切', '⌃X', 'KeyX', 1), k('复制', '⌃C', 'KeyC', 1), k('粘贴', '⌃V', 'KeyV', 1),
          { sep: true }, k('全选', '⌃A', 'KeyA', 1), { sep: true }, k('查找', '⌃F', 'KeyF', 1)];
      case '选择':
        return [k('全选', '⌃A', 'KeyA', 1), k('展开选择', '⌃⇧→', 'ArrowRight', 5), k('添加下一个匹配项', '⌃D', 'KeyD', 1)];
      case '查看':
        return [{ label: '命令面板…', shortcut: '⌃⇧P', action: function () { window.PandaDeskKey && window.PandaDeskKey(id, 'KeyP', 5); } },
          k('打开视图…', '⌃Q', 'KeyQ', 1), { sep: true },
          k('外观：切换主题', '⌃K ⌃T', 'KeyK', 1), { sep: true },
          k('问题', '⌃⇧M', 'KeyM', 5), k('输出', '⌃⇧U', 'KeyU', 5), k('调试控制台', '⌃⇧Y', 'KeyY', 5),
          { sep: true }, k('放大', '⌃=', 'Equal', 1), k('缩小', '⌃-', 'Minus', 1)];
      case '前往':
        return [k('转到文件…', '⌃P', 'KeyP', 1), k('转到符号…', '⌃⇧O', 'KeyO', 5), k('转到行…', '⌃G', 'KeyG', 1), { sep: true }, k('转到定义', 'F12', 'F12', 0)];
      case '运行':
        return [k('启动调试', 'F5', 'F5', 0), k('以非调试模式运行', '⌃F5', 'F5', 1), { sep: true }, k('运行生成任务…', '⌃⇧B', 'KeyB', 5)];
      case '终端':
        return [k('新建终端', '⌃⇧`', 'Backquote', 5), { sep: true }, k('切换终端', '⌃`', 'Backquote', 1), { sep: true }, k('切换面板', '⌃J', 'KeyJ', 1)];
      case '窗口':
        return [{ label: '最小化', action: function () { cmd('x11Op', id, 'minimize'); } },
          { label: '缩放', action: function () { cmd('x11Op', id, 'maximize'); } },
          { sep: true }, { label: '关闭窗口', action: function () { cmd('x11Op', id, 'close'); } }];
      case '帮助':
        return [k('欢迎', '', 'F1', 0), k('键盘快捷方式参考', '⌃K ⌃R', 'KeyK', 1), { sep: true }, { label: '文档', disabled: true }];
      default:
        return [{ label: '关于 Code', disabled: true }, { sep: true },
          { label: '设置', shortcut: '⌃,', action: function () { window.PandaDeskKey && window.PandaDeskKey(id, 'Comma', 1); } },
          { sep: true }, { label: '退出 Code', action: function () { cmd('x11Op', id, 'close'); } }];
    }
  }

  function itemsForTitle(title) {
    var appId = state.appId;
    if (appId === 'vscode') return vscodeItems(title);
    switch (title) {
      case '文件': {
        var fileItems = [
          { label: '新建窗口', shortcut: '⌘N', action: function () { cmd('newWindow', appId); } },
          { sep: true },
          { label: '关闭', shortcut: '⌘W', action: function () { cmd('closeFocused'); } },
          { label: '退出', shortcut: '⌘Q', action: function () { cmd('quit', appId); } }
        ];
        if (state.x11Id) fileItems = fileItems.concat([{ sep: true }]).concat(x11Items());
        return fileItems;
      }
      case 'Shell':
        return [
          { label: '新建窗口', shortcut: '⌘N', action: function () { cmd('newWindow', appId); } },
          { sep: true }
        ].concat(x11Items());
      case '编辑':
        return [
          { label: '撤销', shortcut: '⌘Z', disabled: true },
          { sep: true },
          { label: '剪切', shortcut: '⌘X', disabled: true },
          { label: '拷贝', shortcut: '⌘C', disabled: true },
          { label: '粘贴', shortcut: '⌘V', disabled: true }
        ];
      case '显示':
        return [
          { label: '最小化', shortcut: '⌘M', action: function () { cmd('minimizeFocused'); } },
          { label: '缩放', action: function () { cmd('zoomFocused'); } },
          { label: '进入全屏', shortcut: '⌃⌘F', action: function () { cmd('toggleFullscreen'); } }
        ];
      case '窗口':
        return [
          { label: '最小化', action: function () { cmd('minimizeFocused'); } },
          { label: '缩放', action: function () { cmd('zoomFocused'); } },
          { label: '循环窗口', disabled: true }
        ];
      case '搜索':
      case '查看':
      case '文档':
      case '历史':
      case '书签':
        return [{ label: title + '（暂不可用）', disabled: true }];
      case '帮助':
        return [{ label: 'PandaDesk 帮助', disabled: true }];
      default:
        return [{ label: title, disabled: true }];
    }
  }

  function buildMenuDefs() {
    var app = state.displayName, appId = state.appId;
    var defs = [{
      title: app,
      appMenu: true,
      items: [
        { label: '关于 ' + app, action: function () { cmd('aboutApp', appId); } },
        { label: '偏好设置…', shortcut: '⌘,', action: function () { cmd('preferences', appId); } },
        { sep: true },
        { label: '退出', shortcut: '⌘Q', action: function () { cmd('quit', appId); } }
      ]
    }];
    var titles = state.menus && state.menus.length ? state.menus : defaultTitles(appId, state.wmClass);
    titles.forEach(function (t) { defs.push({ title: t, items: itemsForTitle(t) }); });
    return defs;
  }

  function setApp(appId, displayName, menus) {
    state.appId = appId || state.appId;
    state.displayName = displayName || state.displayName;
    if (Array.isArray(menus)) {
      state.menus = menus;
    } else if (menus && typeof menus === 'object') {
      state.menus = menus.menus || menus.titles || null;
      state.wmClass = menus.wmClass || menus.class || null;
      state.x11Id = menus.x11Id || menus.id || null;
    } else {
      state.menus = null;
    }
    renderMenuBar();
  }

  function renderMenuBar() {
    var left = $('#menubar .mb-left');
    if (!left) return;
    var apple = left.querySelector('.apple');
    $$('.mb-menu, .app-name, .menu', left).forEach(function (el) { el.remove(); });

    buildMenuDefs().forEach(function (def) {
      var wrap = document.createElement('div');
      wrap.className = 'mb-menu' + (def.appMenu ? ' app-menu' : '');
      wrap.dataset.menu = def.title;

      var title = document.createElement('span');
      title.className = 'mb-title menu' + (def.appMenu ? ' app-name' : '');
      title.textContent = def.title;
      wrap.appendChild(title);

      var drop = document.createElement('div');
      drop.className = 'mb-dropdown';
      def.items.forEach(function (item) {
        if (item.sep) {
          var sep = document.createElement('div');
          sep.className = 'mb-sep';
          drop.appendChild(sep);
          return;
        }
        var row = document.createElement('button');
        row.className = 'mb-item' + (item.disabled ? ' disabled' : '');
        row.innerHTML = '<span class="mb-label">' + esc(item.label) + '</span>' +
          (item.shortcut ? '<span class="mb-shortcut">' + esc(item.shortcut) + '</span>' : '');
        row.addEventListener('click', function () {
          closeMenus();
          if (!item.disabled) item.action();
        });
        drop.appendChild(row);
      });
      wrap.appendChild(drop);
      left.appendChild(wrap);
    });

    attachMenuHover(left);
    observeMenuBar();
    pruneOrphans();
  }

  var openTimer = null, closeTimer = null;

  function attachMenuHover(left) {
    $$('.mb-menu', left).forEach(function (wrap) {
      wrap.addEventListener('mouseenter', function () {
        clearTimeout(closeTimer);
        openTimer = setTimeout(function () { openMenu(wrap); }, 100);
      });
      wrap.addEventListener('mouseleave', function () {
        clearTimeout(openTimer);
        closeTimer = setTimeout(function () { closeMenus(); }, 250);
      });
      wrap.querySelector('.mb-title').addEventListener('click', function () {
        if (state.activeMenu === wrap) closeMenus(); else openMenu(wrap);
      });
    });
  }

  function openMenu(wrap) {
    closeMenus();
    wrap.classList.add('open');
    state.activeMenu = wrap;
  }

  function closeMenus() {
    $$('.mb-menu.open').forEach(function (el) { el.classList.remove('open'); });
    state.activeMenu = null;
  }

  // 旧版 app.js 的 setMenuBar 可能往 .mb-left 里塞孤儿 .menu / .app-name，
  // 外壳保持权威：把不属于 .mb-menu 的节点清掉。
  function pruneOrphans() {
    var left = $('#menubar .mb-left');
    if (!left) return;
    $$('.menu, .app-name', left).forEach(function (el) {
      if (!el.closest('.mb-menu')) el.remove();
    });
  }

  var menuObserver = null;
  function observeMenuBar() {
    var left = $('#menubar .mb-left');
    if (!left || menuObserver) return;
    menuObserver = new MutationObserver(function () { pruneOrphans(); });
    menuObserver.observe(left, { childList: true, subtree: true });
  }

  document.addEventListener('mousedown', function (e) {
    if (!e.target.closest('#menubar')) closeMenus();
  });

  /* ------------------------------------------------------------------ */
  /* 全局快捷键                                                          */
  /* ------------------------------------------------------------------ */
  document.addEventListener('keydown', function (e) {
    var typing = /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName);

    // 锁屏：⌃⌘Q
    if (e.ctrlKey && e.metaKey && e.code === 'KeyQ') {
      e.preventDefault();
      lock();
      return;
    }
    if (typing) return;
    if (!e.metaKey) return;

    switch (e.code) {
      case 'KeyW':
        e.preventDefault();
        cmd('closeFocused');
        break;
      case 'KeyQ':
        e.preventDefault();
        cmd('quit', state.appId);
        break;
      case 'KeyM':
        e.preventDefault();
        cmd('minimizeFocused');
        break;
      case 'Comma':
        e.preventDefault();
        cmd('preferences', state.appId);
        break;
      case 'KeyF':
        if (e.ctrlKey) { e.preventDefault(); cmd('toggleFullscreen'); }
        break;
    }
  });

  /* ------------------------------------------------------------------ */
  /* Toast                                                               */
  /* ------------------------------------------------------------------ */
  var toastTimer = null;
  function toast(text) {
    var el = $('#ui-toast');
    if (!el) {
      el = document.createElement('div');
      el.id = 'ui-toast';
      document.body.appendChild(el);
    }
    el.textContent = text;
    el.classList.add('show');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(function () { el.classList.remove('show'); }, 1600);
  }

  /* ------------------------------------------------------------------ */
  /* 环境自证页 ?envtest=1                                               */
  /* ------------------------------------------------------------------ */
  function renderEnvtest() {
    document.body.classList.add('envtest-mode');
    var page = $('#envtest-page');
    if (!page) return;
    page.hidden = false;
    page.innerHTML = '<div class="envtest-card"><h1>服务端环境自证</h1>' +
      '<p class="envtest-sub">?envtest=1 · 下列数值全部取自服务器 <code>/api/env</code> 与服务器出口探测，与浏览器所在设备的 IP / DNS / 时区无关。</p></div>';
    fetchEnv().then(function (env) {
      var ua = navigator.userAgent || '—';
      var uaShort = ua.length > 220 ? ua.slice(0, 220) + '…' : ua;
      var rows = [
        ['出口 IP', dash(env.ip)],
        ['时区', dash(env.timezone)],
        ['CPU 线程数', (env.cpu_threads == null ? '—' : env.cpu_threads) +
          '（浏览器 ' + (navigator.hardwareConcurrency == null ? '—' : navigator.hardwareConcurrency) + '）'],
        ['User-Agent', '<div class="envtest-ua">' + esc(uaShort) + '</div>' +
          '<div class="envtest-note">UA 来自服务器上的 Chromium</div>'],
        ['主机名 / 内核', dash(env.hostname) + ' / ' + dash(env.kernel)]
      ];
      var table = document.createElement('table');
      table.className = 'envtest-table';
      table.innerHTML = '<tbody>' + rows.map(function (r) {
        return '<tr><th>' + esc(r[0]) + '</th><td>' + r[1] + '</td></tr>';
      }).join('') + '</tbody>';
      var card = page.querySelector('.envtest-card');
      card.appendChild(table);
      var foot = document.createElement('div');
      foot.className = 'envtest-foot';
      foot.textContent = '对照：navigator.hardwareConcurrency 在服务器上的 Chromium 中为 ' + navigator.hardwareConcurrency + '，浏览器设备与服务器一致时数值相同。';
      card.appendChild(foot);
    });
  }

  /* ------------------------------------------------------------------ */
  /* 启动                                                                */
  /* ------------------------------------------------------------------ */
  function init() {
    buildScreens();
    observeMenuBar();
    pruneOrphans();
    resumeAudioOnGesture();
    var params = new URLSearchParams(location.search);
    var ui = params.get('ui');

    // ?boot=1 强制重播开机序列：清掉本地已登录标记，直接重跑动画（供截图）。
    // ?boot=1&nologin=1 播完开机后直接停在登录页，不做 token 校验。
    if (params.has('boot')) {
      try { localStorage.removeItem('pandadesk-token'); } catch (e) { /* noop */ }
    }
    BOOT.nologin = params.has('nologin');

    if (params.has('envtest')) { renderEnvtest(); return; }
    if (ui === 'about') { state.authed = true; openAbout(); return; }
    if (ui === 'report') { state.authed = true; openReport(); return; }
    if (ui === 'login') { showLogin(); return; }
    if (ui === 'login-error') {
      showLogin();
      setTimeout(function () {
        $('#login-pass').value = 'wrong-pass';
        showFieldError('#login-card', '#login-pass', '#login-error');
        // 调试取景：周期性重放抖动，便于 headless 截到抖动帧
        setInterval(function () {
          var card = $('#login-card');
          if (!card) return;
          card.classList.remove('shake');
          void card.offsetWidth;
          card.classList.add('shake');
        }, 900);
      }, 350);
      return;
    }
    if (ui === 'lock') { showLock(); return; }
    if (ui === 'menubar') {
      setApp('terminal', '终端', { menus: ['Shell', '编辑', '显示', '窗口', '帮助'], x11Id: 'xterm-1' });
      setTimeout(function () {
        var first = $('.mb-menu');
        if (first) openMenu(first);
      }, 250);
      return;
    }
    startBoot();
  }

  window.PandaUI = {
    requireLogin: requireLogin,
    setApp: setApp,
    openAbout: openAbout,
    openReport: openReport,
    lock: lock,
    logout: logout,
    toast: toast
  };

  window.PandaBoot = {
    setSound: function (on) { BOOT.sound = !!on; },
    getSound: function () { return BOOT.sound; },
    state: BOOT
  };

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();
