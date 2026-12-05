/* ==========================================================================
   PandaDesk · 首次安装向导脚本
   原生 JS，IIFE 包裹；无框架、无外链。
   流程：拉取 /api/setup/state → 三步表单校验 → /api/setup/complete
        → 轮询 /health 直到桌面会话就绪 → 跳转 /
   ========================================================================== */
(function () {
  'use strict';

  /* ----------------------------------------------------------------------
   * 常量与 DOM 引用
   * -------------------------------------------------------------------- */
  var POLL_MAX = 60;          // /health 最大轮询次数
  var POLL_INTERVAL = 1500;   // 轮询间隔（毫秒）

  var $ = function (id) { return document.getElementById(id); };

  var body = document.body;
  var errorBar = $('error-bar');

  var panel1 = $('panel-1');
  var panel2 = $('panel-2');
  var panel3 = $('panel-3');
  var donePanel = $('done-panel');

  var btnBack = $('btn-back');
  var btnNext = $('btn-next');
  var btnSubmit = $('btn-submit');
  var btnRetry = $('btn-retry');

  var fUsername = $('f-username');
  var fPassword = $('f-password');
  var fConfirm = $('f-confirm');
  var hintPassword = $('hint-password');
  var hintConfirm = $('hint-confirm');

  var fHost = $('f-host');
  var fPort = $('f-port');
  var fDomain = $('f-domain');
  var hintDomain = $('hint-domain');

  var paneExisting = $('pane-existing');
  var paneSelfsigned = $('pane-selfsigned');
  var fCert = $('f-cert');
  var fKey = $('f-key');
  var btnGen = $('btn-gen');
  var fCertAuto = $('f-cert-auto');
  var fKeyAuto = $('f-key-auto');
  var selfsignedNote = $('selfsigned-note');

  var fResolution = $('f-resolution');
  var donePath = $('done-path');
  var themeToggle = $('theme-toggle');

  /* ----------------------------------------------------------------------
   * 运行时状态
   * -------------------------------------------------------------------- */
  var state = null;          // /api/setup/state 返回的服务端快照
  var currentStep = 1;
  var pollAttempts = 0;
  var pollTimer = null;
  var pollDone = false;

  /* ----------------------------------------------------------------------
   * 通用工具
   * -------------------------------------------------------------------- */

  // 解析实际外观模式：auto 跟随系统，light/dark 直接返回
  function resolveTheme(value) {
    if (value === 'light' || value === 'dark') { return value; }
    return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
  }

  // 应用外观到 <body data-theme>
  function applyTheme(value) {
    body.dataset.theme = resolveTheme(value);
  }

  // 读取单选组当前值
  function radioValue(name) {
    var el = document.querySelector('input[name="' + name + '"]:checked');
    return el ? el.value : '';
  }

  // 设置单选组选中项
  function setRadio(name, value) {
    var el = document.querySelector('input[name="' + name + '"][value="' + value + '"]');
    if (el) { el.checked = true; }
    syncCheckedLabels();
  }

  // 把单选框的选中态同步到外层 label 的 .is-checked 类（替代 :has()）
  function syncCheckedLabels() {
    document.querySelectorAll('input[type="radio"]').forEach(function (el) {
      var label = el.closest('label');
      if (label) { label.classList.toggle('is-checked', el.checked); }
    });
  }

  // 错误条展示 / 清除
  function showError(message) {
    if (!message) { errorBar.textContent = ''; errorBar.hidden = true; return; }
    errorBar.textContent = message;
    errorBar.hidden = false;
  }

  function clearError() {
    errorBar.textContent = '';
    errorBar.hidden = true;
  }

  // 403：已完成初始化，写接口关闭
  function redirectInitialized() {
    showError('已完成初始化，正在跳转登录页');
    if (pollTimer) { clearTimeout(pollTimer); }
    setTimeout(function () { window.location.replace('/'); }, 600);
  }

  // 统一 fetch 包装：JSON 请求 + 403 拦截
  function request(url, options) {
    return fetch(url, options).then(function (res) {
      if (res.status === 403) {
        redirectInitialized();
        var err = new Error('already initialized');
        err.status = 403;
        throw err;
      }
      return res;
    });
  }

  /* ----------------------------------------------------------------------
   * 状态加载：GET /api/setup/state
   * 若 initialized 为 true，直接跳转首页。
   * -------------------------------------------------------------------- */
  function loadState() {
    return request('/api/setup/state', { cache: 'no-store' })
      .then(function (res) { return res.json(); })
      .then(function (data) {
        state = data;
        if (data.initialized) {
          window.location.replace('/');
          return;
        }
        fillState(data);
      })
      .catch(function (err) {
        if (err && err.status === 403) { return; }
        showError('无法读取安装状态，请刷新页面重试');
      });
  }

  // 把服务端快照回填到只读项与默认选项
  function fillState(data) {
    fHost.value = data.server ? data.server.host : '';
    fPort.value = data.server ? String(data.server.port) : '';
    fDomain.value = data.server ? data.server.public_url : '';

    // 分辨率默认值：优先会话快照，下拉未匹配时保持 1920×1080
    if (data.session && data.session.width && data.session.height) {
      var preset = data.session.width + 'x' + data.session.height;
      var match = fResolution.querySelector('option[value="' + preset + '"]');
      if (match) { fResolution.value = preset; }
    }

    // 外观初始值
    if (data.app && data.app.theme) {
      setRadio('theme', data.app.theme === 'dark' ? 'dark' : 'light');
    }
    if (data.app && data.app.wallpaper) {
      setRadio('wallpaper', data.app.wallpaper);
    }
    applyTheme(radioValue('theme'));
    updateDomainPreview();
  }

  /* ----------------------------------------------------------------------
   * 第 1 步校验：用户名非空、密码 ≥8 位、两次一致
   * -------------------------------------------------------------------- */
  function validateStep1() {
    var username = fUsername.value.trim();
    var password = fPassword.value;
    var confirm = fConfirm.value;
    var ok = true;

    if (!username) { ok = false; }

    var pwLen = Array.from(password).length;
    if (pwLen < 8) {
      hintPassword.textContent = pwLen === 0 ? '密码至少 8 位' : '长度不足，至少 8 位';
      ok = false;
    } else {
      hintPassword.textContent = '已满足长度要求';
    }

    var mismatch = confirm.length > 0 && confirm !== password;
    hintConfirm.hidden = !mismatch;
    fConfirm.classList.toggle('field-error', mismatch);
    if (mismatch) { ok = false; }

    return ok;
  }

  /* ----------------------------------------------------------------------
   * 第 2 步校验：已有证书必须填写两条路径
   * -------------------------------------------------------------------- */
  function validateStep2() {
    var mode = radioValue('tls');
    if (mode === 'existing') {
      if (!fCert.value.trim() || !fKey.value.trim()) { return false; }
    }
    return true;
  }

  /* ----------------------------------------------------------------------
   * 域名清洗：去掉协议头与结尾斜杠，右侧实时预览链接
   * -------------------------------------------------------------------- */
  function sanitizeDomain(raw) {
    return raw.trim()
      .replace(/^https?:\/\//i, '')
      .replace(/\/+$/, '');
  }

  function updateDomainPreview() {
    var domain = sanitizeDomain(fDomain.value);
    fDomain.value = domain;
    hintDomain.textContent = domain ? '将生成链接 https://' + domain + '/' : '';
  }

  /* ----------------------------------------------------------------------
   * TLS 面板切换
   * -------------------------------------------------------------------- */
  function syncTlsPane() {
    var mode = radioValue('tls');
    paneExisting.hidden = mode !== 'existing';
    paneSelfsigned.hidden = mode !== 'selfsigned';
  }

  // 生成自签名证书：POST /api/setup/selfsigned，无 body
  function generateSelfsigned() {
    btnGen.disabled = true;
    showError('');
    request('/api/setup/selfsigned', { method: 'POST' })
      .then(function (res) { return res.json().then(function (data) { return { res: res, data: data }; }); })
      .then(function (pair) {
        if (!pair.res.ok || !pair.data.ok) {
          showError(pair.data.error || '自签名证书生成失败');
          return;
        }
        fCertAuto.value = pair.data.cert || '';
        fKeyAuto.value = pair.data.key || '';
        selfsignedNote.hidden = false;
      })
      .catch(function (err) {
        if (err && err.status === 403) { return; }
        showError('自签名证书生成失败，请检查本机 openssl 环境');
      })
      .then(function () { btnGen.disabled = false; });
  }

  /* ----------------------------------------------------------------------
   * 步骤切换
   * -------------------------------------------------------------------- */
  function goToStep(step) {
    currentStep = step;
    panel1.hidden = step !== 1;
    panel2.hidden = step !== 2;
    panel3.hidden = step !== 3;

    btnBack.hidden = step === 1;
    btnNext.hidden = step === 3;
    btnSubmit.hidden = step !== 3;

    // 步骤指示：当前步高亮，之前的步骤打勾
    var nodes = document.querySelectorAll('.step');
    nodes.forEach(function (node) {
      var n = Number(node.dataset.step);
      node.classList.toggle('is-current', n === step);
      node.classList.toggle('is-done', n < step);
    });

    refreshButtons();
    clearError();
  }

  // 依据当前步校验结果刷新主按钮禁用态
  function refreshButtons() {
    var ok;
    if (currentStep === 1) { ok = validateStep1(); }
    else if (currentStep === 2) { ok = validateStep2(); }
    else { ok = true; }

    btnNext.disabled = !ok;
    btnNext.setAttribute('aria-disabled', String(!ok));
  }

  function nextStep() {
    if (currentStep === 1) {
      if (!validateStep1()) { refreshButtons(); return; }
      goToStep(2);
    } else if (currentStep === 2) {
      if (!validateStep2()) { showError('请填写证书与私钥路径'); return; }
      goToStep(3);
    }
  }

  function backStep() {
    if (currentStep === 2) { goToStep(1); }
    else if (currentStep === 3) { goToStep(2); }
  }

  /* ----------------------------------------------------------------------
   * 提交安装：POST /api/setup/complete
   * -------------------------------------------------------------------- */
  function buildPayload() {
    var mode = radioValue('tls');
    var cert = '';
    var key = '';
    if (mode === 'existing') {
      cert = fCert.value.trim();
      key = fKey.value.trim();
    } else if (mode === 'selfsigned') {
      cert = fCertAuto.value.trim();
      key = fKeyAuto.value.trim();
    }

    var resolution = fResolution.value.split('x');
    var themeRaw = radioValue('theme');

    return {
      username: fUsername.value.trim(),
      password: fPassword.value,
      public_url: sanitizeDomain(fDomain.value),
      tls: { mode: mode, cert: cert, key: key },
      theme: resolveTheme(themeRaw),
      wallpaper: radioValue('wallpaper'),
      width: Number(resolution[0]),
      height: Number(resolution[1]),
      display: state && state.session ? state.session.display : ':102',
      apps: state && state.session ? Boolean(state.session.apps) : true
    };
  }

  function submitComplete() {
    var payload = buildPayload();
    btnSubmit.disabled = true;
    btnSubmit.setAttribute('aria-disabled', 'true');

    request('/api/setup/complete', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(payload)
    })
      .then(function (res) {
        return res.json().then(function (data) { return { res: res, data: data }; });
      })
      .then(function (pair) {
        if (!pair.res.ok || !pair.data.ok) {
          showError(pair.data.error || '提交失败，请检查填写内容');
          btnSubmit.disabled = false;
          btnSubmit.setAttribute('aria-disabled', 'false');
          return;
        }
        enterDone(pair.data.config_path || '');
      })
      .catch(function (err) {
        if (err && err.status === 403) { return; }
        showError('网络异常，提交未完成');
        btnSubmit.disabled = false;
        btnSubmit.setAttribute('aria-disabled', 'false');
      });
  }

  // 进入完成态：隐藏表单，展示加载环与配置路径
  function enterDone(configPath) {
    panel1.hidden = true;
    panel2.hidden = true;
    panel3.hidden = true;
    btnBack.hidden = true;
    btnNext.hidden = true;
    btnSubmit.hidden = true;
    donePanel.hidden = false;
    donePath.textContent = configPath ? '配置路径：' + configPath : '';
    btnRetry.hidden = true;
    pollAttempts = 0;
    pollDone = false;
    pollHealth();
  }

  /* ----------------------------------------------------------------------
   * 轮询 /health：200 且 body 不是 'setup' 即视为桌面会话就绪。
   * 切换期间连接会被拒（connection refused），必须 catch 并继续轮询。
   * -------------------------------------------------------------------- */
  function pollHealth() {
    if (pollDone) { return; }

    fetch('/health', { cache: 'no-store' })
      .then(function (res) {
        return res.text().then(function (text) {
          return { status: res.status, body: text.trim() };
        });
      })
      .then(function (probe) {
        if (probe.status === 200 && probe.body !== 'setup') {
          pollDone = true;
          window.location.replace('/');
          return;
        }
        scheduleNextPoll();
      })
      .catch(function () {
        // 进程切换监听端口时连接被拒，忽略并继续
        scheduleNextPoll();
      });
  }

  function scheduleNextPoll() {
    pollAttempts += 1;
    if (pollAttempts >= POLL_MAX) {
      btnRetry.hidden = false;
      return;
    }
    pollTimer = setTimeout(pollHealth, POLL_INTERVAL);
  }

  function retryPoll() {
    btnRetry.hidden = true;
    pollAttempts = 0;
    pollHealth();
  }

  /* ----------------------------------------------------------------------
   * 顶部外观切换：auto → light → dark 循环
   * -------------------------------------------------------------------- */
  function cycleTheme() {
    var order = ['auto', 'light', 'dark'];
    var current = radioValue('theme') || 'auto';
    var next = order[(order.indexOf(current) + 1) % order.length];
    setRadio('theme', next);
    applyTheme(next);
  }

  /* ----------------------------------------------------------------------
   * 事件绑定
   * -------------------------------------------------------------------- */
  function bindEvents() {
    // 任意单选切换后同步外层标签的 .is-checked 态
    document.addEventListener('change', function (ev) {
      if (ev.target && ev.target.type === 'radio') { syncCheckedLabels(); }
    });

    // 第 1 步：输入即校验
    [fUsername, fPassword, fConfirm].forEach(function (el) {
      el.addEventListener('input', refreshButtons);
    });

    // 域名清洗与预览
    fDomain.addEventListener('input', updateDomainPreview);

    // TLS 单选切换
    document.querySelectorAll('input[name="tls"]').forEach(function (el) {
      el.addEventListener('change', function () {
        syncTlsPane();
        refreshButtons();
      });
    });

    btnGen.addEventListener('click', generateSelfsigned);

    // 壁纸选中：冷调项附加强制深色
    document.querySelectorAll('input[name="wallpaper"]').forEach(function (el) {
      el.addEventListener('change', function () {
        var forced = el.dataset.forceTheme;
        if (forced) {
          setRadio('theme', forced);
          applyTheme(forced);
        }
      });
    });

    // 外观模式单选
    document.querySelectorAll('input[name="theme"]').forEach(function (el) {
      el.addEventListener('change', function () { applyTheme(el.value); });
    });

    // 按钮
    btnNext.addEventListener('click', nextStep);
    btnBack.addEventListener('click', backStep);
    btnSubmit.addEventListener('click', submitComplete);
    btnRetry.addEventListener('click', retryPoll);
    themeToggle.addEventListener('click', cycleTheme);

    // 键盘可达：第 1、2 步按 Enter 进入下一步；第 3 步 Enter 提交
    [panel1, panel2, panel3].forEach(function (panel) {
      panel.addEventListener('keydown', function (ev) {
        if (ev.key !== 'Enter') { return; }
        var tag = ev.target.tagName;
        if (tag === 'SELECT' || tag === 'TEXTAREA') { return; }
        ev.preventDefault();
        if (currentStep === 3) { submitComplete(); }
        else { nextStep(); }
      });
    });
  }

  /* ----------------------------------------------------------------------
   * 启动
   * -------------------------------------------------------------------- */
  function init() {
    bindEvents();
    syncCheckedLabels();
    syncTlsPane();
    loadState().then(function () {
      syncCheckedLabels();
      goToStep(1);
    });
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();
