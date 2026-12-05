// PandaDesk 客户端：GPU 合成器。服务器只送窗口像素，桌面壳、窗口装饰、
// 阴影、拖动全部在本机 GPU 上绘制。

(() => {
  window.addEventListener('error', (event) => {
    window.__bootError = `${event.message} @${event.filename}:${event.lineno}:${event.colno}`;
  });
  const canvas = document.getElementById('screen');
  const statusEl = document.getElementById('status');
  const sessionEl = document.getElementById('session');
  const rttEl = document.getElementById('rtt');
  const fpsEl = document.getElementById('fps');
  const kbpsEl = document.getElementById('kbps');
  const winEl = document.getElementById('windows');
  const echoEl = document.getElementById('echo');

  const gl = canvas.getContext('webgl2', {
    alpha: false,
    antialias: false,
    depth: false,
    stencil: false,
    desynchronized: true,
    powerPreference: 'high-performance',
  });

  if (!gl) {
    sessionEl.textContent = '当前浏览器不支持 WebGL2';
    return;
  }

  const DESK = { w: 1920, h: 1080 };
  const TITLE_H = 30;
  const state = {
    tile: 64,
    ready: false,
    windows: new Map(),
    focus: 0,
    view: { scale: 1, ox: 0, oy: 0 },
    drag: null,
    hover: 0,
    lightHint: 0,
    theme: 'light',
    seq: 0,
    ws: null,
    // 服务端下发的清晰度 / 编码模式：scale 超采样倍率，whole 整窗编码。
    quality: { scale: 1, bands: 1, whole: false, level: 'standard' },
  };
  // 整窗编码帧的瓦片序号占位，与服务端 WHOLE_INDEX 对齐。
  const WHOLE_INDEX = 0xffffffff;
  // 被最小化的 X11 窗口：id -> 标题（服务端 unmap 后不再出现在场景里）
  const minimizedX11 = new Map();

  gl.enable(gl.BLEND);
  gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
  gl.disable(gl.DEPTH_TEST);

  const VS = `#version 300 es
    in vec2 a_pos;
    uniform vec2 u_screen;
    uniform vec3 u_view;
    uniform vec4 u_rect;
    out vec2 v_local;
    void main() {
      vec2 p = u_rect.xy + a_pos * u_rect.zw;
      vec2 s = p * u_view.x + u_view.yz;
      gl_Position = vec4(s.x / u_screen.x * 2.0 - 1.0, 1.0 - s.y / u_screen.y * 2.0, 0.0, 1.0);
      v_local = a_pos * u_rect.zw;
    }`;

  const PANEL_FS = `#version 300 es
    precision highp float;
    in vec2 v_local;
    uniform vec4 u_rect;
    uniform float u_radius;
    uniform vec4 u_fill;
    uniform vec4 u_border;
    uniform vec4 u_title_fill;
    uniform float u_title_h;
    uniform int u_mode;
    uniform vec2 u_inner_center;
    uniform vec2 u_inner_half;
    out vec4 out_color;

    float sd_round(vec2 p, vec2 half_size, float r) {
      vec2 q = abs(p) - half_size + vec2(r);
      return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
    }

    void main() {
      vec2 half_size = u_rect.zw * 0.5;
      float r = min(u_radius, min(half_size.x, half_size.y));
      float d = sd_round(v_local - half_size, half_size, r);

      if (u_mode == 1) {
        float inner = sd_round(v_local - u_inner_center, u_inner_half, u_radius);
        float a = (1.0 - smoothstep(0.0, 42.0, max(inner, 0.0))) * 0.18;
        out_color = vec4(0.0, 0.0, 0.0, a);
        return;
      }
      if (u_mode == 3) {
        float inner = sd_round(v_local - u_inner_center, u_inner_half, u_radius);
        float a = exp(-max(inner, 0.0) / 18.0) * 0.09 * step(0.0, inner);
        out_color = vec4(0.0, 0.0, 0.0, a);
        return;
      }
      float cov = clamp(0.5 - d, 0.0, 1.0);
      float ring = (1.0 - smoothstep(0.7, 1.9, abs(d))) * cov;

      if (u_mode == 2) {
        out_color = vec4(u_border.rgb, u_border.a * ring);
        return;
      }

      vec4 body = v_local.y < u_title_h ? u_title_fill : u_fill;
      float ra = u_border.a * ring;
      vec3 rgb = mix(body.rgb, u_border.rgb, ra);
      float a = body.a * cov;
      a = a + ra * (1.0 - a);
      out_color = vec4(rgb, a);
    }`;

  const TEX_FS = `#version 300 es
    precision highp float;
    in vec2 v_local;
    uniform vec4 u_rect;
    uniform sampler2D u_tex;
    uniform float u_alpha;
    uniform int u_clip;
    uniform float u_radius;
    uniform vec2 u_uv;
    out vec4 out_color;

    float sd_round(vec2 p, vec2 half_size, float r) {
      vec2 q = abs(p) - half_size + vec2(r);
      return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
    }

    void main() {
      vec2 uv = vec2(v_local.x / u_rect.zw.x, u_uv.x + v_local.y / u_rect.zw.y * (u_uv.y - u_uv.x));
      if (u_clip == 1) {
        float d = sd_round(v_local - u_rect.zw * 0.5, u_rect.zw * 0.5, u_radius);
        if (d > 0.0) {
          discard;
        }
      }
      vec4 c = texture(u_tex, uv);
      out_color = vec4(c.rgb, c.a * u_alpha);
    }`;

  const IMG_VS = `#version 300 es
    in vec2 a_pos;
    out vec2 v_uv;
    uniform vec4 u_uv;
    void main() {
      v_uv = u_uv.xy + a_pos * u_uv.zw;
      gl_Position = vec4(a_pos * 2.0 - 1.0, 0.0, 1.0);
    }`;

  const IMG_FS = `#version 300 es
    precision highp float;
    in vec2 v_uv;
    uniform sampler2D u_tex;
    out vec4 out_color;
    void main() { out_color = texture(u_tex, v_uv); }`;

  const BG_VS = `#version 300 es
    in vec2 a_pos;
    void main() { gl_Position = vec4(a_pos * 2.0 - 1.0, 0.0, 1.0); }`;

  const BG_FS = `#version 300 es
    precision highp float;
    uniform vec2 u_px;
    out vec4 out_color;
    void main() {
      vec2 p = gl_FragCoord.xy / u_px;
      vec3 top = vec3(0.048, 0.055, 0.066);
      vec3 bottom = vec3(0.088, 0.096, 0.110);
      vec3 c = mix(bottom, top, p.y);
      float d = distance(p, vec2(0.88, 0.90));
      c += vec3(0.018, 0.028, 0.020) * smoothstep(0.55, 0.0, d);
      out_color = vec4(c, 1.0);
    }`;

  function compile(type, source) {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, source);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
      throw new Error(gl.getShaderInfoLog(shader) || 'shader error');
    }
    return shader;
  }

  function program(vs, fs) {
    const p = gl.createProgram();
    gl.attachShader(p, compile(gl.VERTEX_SHADER, vs));
    gl.attachShader(p, compile(gl.FRAGMENT_SHADER, fs));
    gl.linkProgram(p);
    if (!gl.getProgramParameter(p, gl.LINK_STATUS)) {
      throw new Error(gl.getProgramInfoLog(p) || 'link error');
    }
    const vao = gl.createVertexArray();
    gl.bindVertexArray(vao);
    const buf = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buf);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([0, 0, 1, 0, 0, 1, 1, 1]), gl.STATIC_DRAW);
    const loc = gl.getAttribLocation(p, 'a_pos');
    gl.enableVertexAttribArray(loc);
    gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
    gl.bindVertexArray(null);
    return { p, vao, u: (name) => gl.getUniformLocation(p, name) };
  }

  const panel = program(VS, PANEL_FS);
  const tex = program(VS, TEX_FS);
  const bg = program(BG_VS, BG_FS);
  const imgProg = program(IMG_VS, IMG_FS);
  const uImg = { uv: imgProg.u('u_uv'), sampler: imgProg.u('u_tex') };

  function drawWallpaperCover(cw, ch) {
    const img = art.wallpaperSize;
    if (!img) return false;
    const canvasAspect = cw / ch;
    const imageAspect = img.w / img.h;
    let uv = [0, 0, 1, 1];
    if (imageAspect > canvasAspect) {
      const width = canvasAspect / imageAspect;
      uv = [(1 - width) / 2, 0, width, 1];
    } else {
      const height = imageAspect / canvasAspect;
      uv = [0, (1 - height) / 2, 1, height];
    }
    gl.useProgram(imgProg.p);
    gl.bindVertexArray(imgProg.vao);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, art.wallpaper);
    gl.uniform1i(uImg.sampler, 0);
    gl.uniform4f(uImg.uv, uv[0], uv[1], uv[2], uv[3]);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    return true;
  }

  const uPanel = {
    screen: panel.u('u_screen'),
    view: panel.u('u_view'),
    rect: panel.u('u_rect'),
    radius: panel.u('u_radius'),
    fill: panel.u('u_fill'),
    border: panel.u('u_border'),
    titleFill: panel.u('u_title_fill'),
    titleH: panel.u('u_title_h'),
    mode: panel.u('u_mode'),
    innerCenter: panel.u('u_inner_center'),
    innerHalf: panel.u('u_inner_half'),
  };
  const uTex = {
    screen: tex.u('u_screen'),
    view: tex.u('u_view'),
    rect: tex.u('u_rect'),
    sampler: tex.u('u_tex'),
    alpha: tex.u('u_alpha'),
    clip: tex.u('u_clip'),
    radius: tex.u('u_radius'),
    uv: tex.u('u_uv'),
  };
  const uBg = { px: bg.u('u_px') };

  const art = { wallpaper: null, icons: {}, texts: new Map() };

  function imageTexture(image, flip = false) {
    const t = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, t);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, true);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, flip);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, image);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    return t;
  }

  function loadArt() {
    const wallpaper = new Image();
    wallpaper.onerror = () => {
      setTimeout(() => { wallpaper.src = `/wallpaper.jpg?r=${Date.now()}`; }, 800);
    };
    wallpaper.onload = () => {
      art.wallpaper = imageTexture(wallpaper, true);
      art.wallpaperSize = { w: wallpaper.naturalWidth, h: wallpaper.naturalHeight };
      requestDraw();
    };
    wallpaper.src = '/wallpaper.jpg';

    for (const name of ['finder', 'terminal', 'appstore', 'launchpad', 'safari', 'system-preferences']) {
      const img = new Image();
      img.onload = () => {
        art.icons[name] = imageTexture(img);
        requestDraw();
      };
      let tries = 0;
      img.onerror = () => {
        if (tries++ < 2) setTimeout(() => { img.src = `/icons/${name}?r=${tries}`; }, 600);
      };
      img.src = `/icons/${name}`;
    }
  }

  function hexToRgba(hex, alpha) {
    const n = parseInt(hex.slice(1), 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => v / 255).concat(alpha);
  }

  function textTexture(key, text, font, color = 'rgba(235,238,242,0.92)') {
    const cacheKey = `${key}|${text}`;
    const cached = art.texts.get(cacheKey);
    if (cached) return cached;

    const probe = document.createElement('canvas').getContext('2d');
    probe.font = font;
    const width = Math.ceil(probe.measureText(text).width) + 8;
    const height = 20;
    const c = document.createElement('canvas');
    c.width = width;
    c.height = height;
    const ctx = c.getContext('2d');
    ctx.font = font;
    ctx.textBaseline = 'middle';
    ctx.fillStyle = color;
    ctx.fillText(text, 4, 10);

    const t = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, t);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, true);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, c);
    const entry = { texture: t, w: width, h: height };
    art.texts.set(cacheKey, entry);
    return entry;
  }

  function fit() {
    const w = canvas.clientWidth;
    const h = canvas.clientHeight;
    const scale = Math.min(w / DESK.w, h / DESK.h);
    return { scale, ox: (w - DESK.w * scale) * 0.5, oy: (h - DESK.h * scale) * 0.5 };
  }

  function panelDraw(rect, opts) {
    gl.useProgram(panel.p);
    gl.bindVertexArray(panel.vao);
    gl.uniform2f(uPanel.screen, canvas.clientWidth, canvas.clientHeight);
    gl.uniform3f(uPanel.view, state.view.scale, state.view.ox, state.view.oy);
    gl.uniform4f(uPanel.rect, rect.x, rect.y, rect.w, rect.h);
    gl.uniform1f(uPanel.radius, opts.radius ?? 10);
    gl.uniform4fv(uPanel.fill, opts.fill ?? [0, 0, 0, 0]);
    gl.uniform4fv(uPanel.border, opts.border ?? [0, 0, 0, 0]);
    gl.uniform4fv(uPanel.titleFill, opts.titleFill ?? [0, 0, 0, 0]);
    gl.uniform1f(uPanel.titleH, opts.titleH ?? 0);
    gl.uniform1i(uPanel.mode, opts.mode ?? 0);
    gl.uniform2f(uPanel.innerCenter, opts.innerCenter?.[0] ?? 0, opts.innerCenter?.[1] ?? 0);
    gl.uniform2f(uPanel.innerHalf, opts.innerHalf?.[0] ?? 1, opts.innerHalf?.[1] ?? 1);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  function texDraw(texture, rect, opts = {}) {
    gl.useProgram(tex.p);
    gl.bindVertexArray(tex.vao);
    gl.uniform2f(uTex.screen, canvas.clientWidth, canvas.clientHeight);
    gl.uniform3f(uTex.view, state.view.scale, state.view.ox, state.view.oy);
    gl.uniform4f(uTex.rect, rect.x, rect.y, rect.w, rect.h);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.uniform1i(uTex.sampler, 0);
    gl.uniform1f(uTex.alpha, opts.alpha ?? 1);
    gl.uniform1i(uTex.clip, opts.clip ? 1 : 0);
    gl.uniform1f(uTex.radius, opts.radius ?? 0);
    gl.uniform2f(uTex.uv, opts.uv?.[0] ?? 0, opts.uv?.[1] ?? 1);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  }

  function draw() {
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const cw = Math.max(1, Math.floor(canvas.clientWidth * dpr));
    const ch = Math.max(1, Math.floor(canvas.clientHeight * dpr));
    if (canvas.width !== cw || canvas.height !== ch) {
      canvas.width = cw;
      canvas.height = ch;
    }

    state.view = fit();
    gl.viewport(0, 0, cw, ch);
    gl.clearColor(0.043, 0.051, 0.063, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);

    if (art.wallpaper && drawWallpaperCover(cw, ch)) {
      // 壁纸铺满视口，桌面按比例居中（上下留边也由壁纸覆盖）
    } else {
      gl.useProgram(bg.p);
      gl.bindVertexArray(bg.vao);
      gl.uniform2f(uBg.px, cw, ch);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    }

    if (!state.ready) {
      return;
    }

    const list = [...state.windows.values()].sort((a, b) => a.info.z - b.info.z);
    for (const win of list) {
      drawWindow(win);
    }
  }

  const THEMES = {
    light: {
      body: [0.972, 0.976, 0.981, 0.99],
      title: [0.945, 0.949, 0.955, 0.99],
      border: [0, 0, 0, 0.14],
      borderFocus: [0, 0, 0, 0.24],
      titleColor: 'rgba(30,32,36,0.95)',
      shadow: 0.12,
    },
    dark: {
      body: [0.055, 0.060, 0.070, 0.96],
      title: [0.082, 0.088, 0.100, 0.97],
      border: [1, 1, 1, 0.10],
      borderFocus: [1, 1, 1, 0.26],
      titleColor: 'rgba(235,238,242,0.92)',
      shadow: 0.30,
    },
  };

  function palette() {
    return THEMES[state.theme] || THEMES.light;
  }

  function applyTheme(mode) {
    fetch('/api/theme', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ mode }) }).catch(() => {});
    state.theme = mode;
    document.body.dataset.theme = mode;
    try { localStorage.setItem('pandadesk-theme', mode); } catch (err) { /* ignore */ }
    for (const win of state.windows.values()) {
      win.title = '';
      buildTitle(win);
    }
    document.querySelectorAll('.swatch').forEach((el) => {
      el.classList.toggle('active', el.dataset.theme === mode);
    });
    requestDraw();
  }

  function drawWindow(win) {
    const info = win.info;
    const x = win.local ? win.local.x : info.x;
    const y = win.local ? win.local.y : info.y;
    const w = info.w;
    const h = info.h;
    const chrome = info.chrome !== false;
    const top = chrome ? TITLE_H : 0;
    const focused = state.focus === info.id;
    const hovered = state.hover === info.id;
    const tone = palette();


    panelDraw(
      { x: x - 50, y: y - top - 50, w: w + 100, h: h + top + 100 },
      {
        mode: 3,
        radius: 12,
        innerCenter: [50 + w / 2, 50 + top + h / 2],
        innerHalf: [w / 2, (top + h) / 2],
      },
    );

    if (chrome) {
      panelDraw({ x, y: y - TITLE_H, w, h: h + TITLE_H }, {
        mode: 0,
        radius: 11,
        fill: tone.body,
        titleFill: tone.title,
        border: focused ? tone.borderFocus : tone.border,
        titleH: TITLE_H,
      });
    }

    if (win.texture) {
      const inset = info.inset || 0;
      const uvTop = h > 0 ? inset / h : 0;
      texDraw(win.texture, { x, y, w, h }, { clip: true, radius: 10, uv: [uvTop, 1] });
    }

    panelDraw({ x, y: y - top, w, h: h + top }, {
      mode: 2,
      radius: 10,
      border: focused ? tone.borderFocus : tone.border,
    });

    if (chrome && win.titleTexture && win.titleW > 0) {
      texDraw(
        win.titleTexture,
        { x: x + (w - win.titleW) / 2, y: y - TITLE_H + 6, w: win.titleW, h: win.titleH },
        { alpha: focused ? 0.96 : 0.62 },
      );
    }

    if (chrome) {
      panelDraw(
        { x: x + 10, y: y - TITLE_H + 0.5, w: w - 20, h: 1 },
        { mode: 0, radius: 0.5, fill: [1, 1, 1, focused ? 0.5 : 0.28] },
      );
    }

    if (chrome) {
      const lights = ['#ff5f57', '#febc2e', '#28c840'];
      const hover = state.lightHint === win.info.id;
      const size = hover ? 17 : 13;
      const step = hover ? 23 : 20;
      const dy = hover ? 1.5 : 0;
      // 供自动化断言：当前交通灯直径 / 间距 / 是否放大态。
      window.__pdLight = { id: win.info.id, size, step, hover };
      for (let i = 0; i < 3; i += 1) {
        panelDraw(
          { x: x + 14 + i * step, y: y - TITLE_H + 8.5 - dy, w: size, h: size },
          { mode: 0, radius: size / 2, fill: hexToRgba(lights[i], focused ? 1 : 0.72), border: [0, 0, 0, 0.22] },
        );
      }
    }
  }

  function requestDraw() {
    requestAnimationFrame(draw);
  }

  // ---------- 场景与瓦片 ----------

  function newTexture(w, h) {
    const t = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, t);
    const mip = state.quality.scale >= 2;
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, mip ? gl.LINEAR_MIPMAP_LINEAR : gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, w, h, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    return t;
  }

  // 清晰度档位变更后，重设所有窗口纹理的过滤方式：2x 档位用线性 + mipmap。
  function applyQualityFilter() {
    const mip = state.quality.scale >= 2;
    for (const win of state.windows.values()) {
      gl.bindTexture(gl.TEXTURE_2D, win.texture);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, mip ? gl.LINEAR_MIPMAP_LINEAR : gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      if (mip) {
        try { gl.generateMipmap(gl.TEXTURE_2D); } catch (err) { /* 纹理未就绪时跳过 */ }
      }
    }
  }

  function createWindow(info) {
    const win = {
      info: { ...info },
      texture: newTexture(info.w, info.h),
      cols: Math.ceil(info.w / state.tile),
      rows: Math.ceil(info.h / state.tile),
      tiles: new Uint32Array(Math.ceil(info.w / state.tile) * Math.ceil(info.h / state.tile)),
      have: new Set(),
      titleTexture: null,
      titleW: 0,
      titleH: 0,
      title: '',
      local: null,
      pending: 0,
    };
    buildTitle(win);
    return win;
  }

  function disposeWindow(win) {
    if (win.texture) gl.deleteTexture(win.texture);
    if (win.titleTexture) gl.deleteTexture(win.titleTexture);
  }

  function buildTitle(win) {
    const text = win.info.title || 'Window';
    if (text === win.title) return;
    win.title = text;
    const pad = 6;
    const probe = document.createElement('canvas').getContext('2d');
    const font = '500 12.5px Inter, -apple-system, "SF Pro Text", "Segoe UI", Roboto, "Noto Sans SC", sans-serif';
    probe.font = font;
    const avail = win.info.w - 150;
    if (avail < 40) {
      win.titleW = 0;
      win.titleH = 0;
      return;
    }
    const width = Math.max(24, Math.min(avail, Math.ceil(probe.measureText(text).width) + pad * 2));
    const c = document.createElement('canvas');
    c.width = width;
    c.height = 20;
    const ctx = c.getContext('2d');
    ctx.font = font;
    ctx.textBaseline = 'middle';
    ctx.fillStyle = palette().titleColor;
    ctx.fillText(text, pad, 10, width - pad * 2);

    if (!win.titleTexture) {
      win.titleTexture = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, win.titleTexture);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    }
    gl.bindTexture(gl.TEXTURE_2D, win.titleTexture);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, false);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, c);
    win.titleW = width;
    win.titleH = 18;
  }

  function applyScene(message) {
    const incoming = new Map(message.windows.map((w) => [w.id, w]));

    for (const [id, win] of state.windows) {
      if (!incoming.has(id)) {
        disposeWindow(win);
        state.windows.delete(id);
      }
    }

    for (const [id, info] of incoming) {
      let win = state.windows.get(id);
      if (!win) {
        win = createWindow(info);
        state.windows.set(id, win);
        continue;
      }
      if (win.info.w !== info.w || win.info.h !== info.h) {
        if (win.texture) gl.deleteTexture(win.texture);
        win.texture = newTexture(info.w, info.h);
        win.cols = Math.ceil(info.w / state.tile);
        win.rows = Math.ceil(info.h / state.tile);
        win.tiles = new Uint32Array(win.cols * win.rows);
        win.have.clear();
        win.info = { ...info };
      } else if (win.pending && Date.now() < win.pending) {
        win.info = { ...info, x: win.info.x, y: win.info.y };
      } else {
        win.pending = 0;
        win.info = { ...info };
      }
      if (win.info.title !== info.title) {
        win.info.title = info.title;
        buildTitle(win);
      }
    }

    noteX11Minimized(incoming);
    state.focus = message.focus ?? 0;
    // 页面刚加载/重载时没有“点击过 X11 窗口”，菜单栏会停在空白；
    // 首次拿到场景就按最上层 X11 窗口设置一次菜单（之后交给真实点击）。
    if (!menuInitedForX11 && state.windows.size) {
      const top = [...state.windows.values()].filter((w) => w.info).pop();
      if (top) {
        menuInitedForX11 = true;
        try { setMenuForX11(top.info); } catch (err) { /* ignore */ }
      }
    }
    syncDock();
    try { refreshDockState(); } catch (err) { /* ignore */ }
    requestVisibleTiles();
    requestDraw();
  }

  let lastX11 = new Map();
  let menuInitedForX11 = false;

  // X11 窗口从场景里消失（被红灯/黄灯处理）时登记为“已最小化”，
  // 让 Dock 显示指示点并能点回；重新出现则清除。
  function noteX11Minimized(incoming) {
    const now = new Map();
    for (const [id, info] of incoming) {
      if (info.class || info.title) now.set(id, info.title || info.class || '');
    }
    for (const [id, title] of lastX11) {
      if (!now.has(id) && !minimizedX11.has(id)) minimizedX11.set(id, title);
    }
    for (const id of [...minimizedX11.keys()]) {
      if (now.has(id)) minimizedX11.delete(id);
    }
    lastX11 = now;
    // 最后一个 X11 窗口关闭/最小化后，菜单栏回到访达，避免停在 “Code” 上。
    if (now.size === 0 && typeof window.PandaUI?.setApp === 'function') {
      window.PandaUI.setApp('finder', '访达', {
        titles: ['文件', '编辑', '显示', '前往', '窗口', '帮助'],
      });
      activeApp = '访达';
    }
  }

  function requestVisibleTiles() {
    if (!state.ready) return;
    const cssW = canvas.clientWidth;
    const cssH = canvas.clientHeight;
    const v = state.view;
    const x0 = (0 - v.ox) / v.scale;
    const y0 = (0 - v.oy) / v.scale;
    const x1 = (cssW - v.ox) / v.scale;
    const y1 = (cssH - v.oy) / v.scale;

    for (const win of state.windows.values()) {
      const info = win.info;
      const vx0 = Math.max(info.x, x0);
      const vy0 = Math.max(info.y, y0);
      const vx1 = Math.min(info.x + info.w, x1);
      const vy1 = Math.min(info.y + info.h, y1);
      if (vx1 <= vx0 || vy1 <= vy0) continue;

      const tx0 = Math.max(0, Math.floor((vx0 - info.x) / state.tile));
      const ty0 = Math.max(0, Math.floor((vy0 - info.y) / state.tile));
      const tx1 = Math.min(win.cols - 1, Math.floor((vx1 - info.x) / state.tile));
      const ty1 = Math.min(win.rows - 1, Math.floor((vy1 - info.y) / state.tile));

      const missing = [];
      for (let ty = ty0; ty <= ty1; ty += 1) {
        for (let tx = tx0; tx <= tx1; tx += 1) {
          const index = ty * win.cols + tx;
          if (!win.have.has(index)) missing.push(index);
        }
      }
      for (let i = 0; i < missing.length; i += 64) {
        send({
          t: 'request_tiles',
          window: info.id,
          frame: 0,
          tiles: missing.slice(i, i + 64),
        });
      }
    }
  }

  async function gunzip(bytes) {
    const stream = new Blob([bytes]).stream().pipeThrough(new DecompressionStream('gzip'));
    return new Response(stream).arrayBuffer();
  }

  async function onTile(buffer) {
    const header = new DataView(buffer, 0, 20);
    const id = header.getUint32(0, true);
    const frame = header.getUint32(4, true);
    const index = header.getUint32(8, true);
    const x = header.getUint16(12, true);
    const y = header.getUint16(14, true);
    const w = header.getUint16(16, true);
    const h = header.getUint16(18, true);

    const win = state.windows.get(id);
    if (!win) return;

    const raw = await gunzip(new Uint8Array(buffer, 20));
    const pixels = new Uint8Array(raw);
    if (pixels.length !== w * h * 4) return;

    if (index === WHOLE_INDEX) {
      // 整窗编码：一次上传整块窗口像素，标记全部瓦片已就绪。
      gl.bindTexture(gl.TEXTURE_2D, win.texture);
      gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, w, h, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
      win.tiles.fill(frame);
      win.have.clear();
      for (let i = 0; i < win.tiles.length; i += 1) win.have.add(i);
      bytesThisSecond += buffer.byteLength;
      tilesThisSecond += 1;
      requestDraw();
      return;
    }

    if (index >= win.tiles.length) return;
    if (frame < win.tiles[index]) return;

    win.tiles[index] = frame;
    win.have.add(index);
    gl.bindTexture(gl.TEXTURE_2D, win.texture);
    gl.texSubImage2D(gl.TEXTURE_2D, 0, x, y, w, h, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
    bytesThisSecond += buffer.byteLength;
    tilesThisSecond += 1;
    requestDraw();
  }

  // ---------- 输入 ----------

  function desktopPoint(event) {
    const rect = canvas.getBoundingClientRect();
    const v = state.view;
    return {
      x: (event.clientX - rect.left - v.ox) / v.scale,
      y: (event.clientY - rect.top - v.oy) / v.scale,
    };
  }

  function hitTest(p) {
    const list = [...state.windows.values()].sort((a, b) => b.info.z - a.info.z);
    for (const win of list) {
      const info = win.info;
      const x = win.local ? win.local.x : info.x;
      const y = win.local ? win.local.y : info.y;
      const chrome = info.chrome !== false;
      const top = chrome ? TITLE_H : 30;
      if (p.x >= x && p.x <= x + info.w && p.y >= y - top && p.y <= y + info.h) {
        const inTitle = p.y < y;
        return { win, title: inTitle && (chrome || p.x < x + 80) };
      }
    }
    return null;
  }

  // ---------- X11 窗口交通灯 ----------

  function lightLayout(win) {
    const info = win.info;
    if (info.chrome === false) return null;
    const x = win.local ? win.local.x : info.x;
    const y = win.local ? win.local.y : info.y;
    return { x, y, top: y - TITLE_H };
  }

  // 返回 0 红 / 1 黄 / 2 绿；-1 不在交通灯上。
  function lightIndexAt(p, win) {
    const box = lightLayout(win);
    if (!box) return -1;
    for (let i = 0; i < 3; i += 1) {
      const lx = box.x + 14 + i * 20;
      const ly = box.top + 8.5;
      if (p.x >= lx - 2 && p.x <= lx + 15 && p.y >= ly - 2 && p.y <= ly + 15) return i;
    }
    return -1;
  }

  // 真机行为：鼠标停在整组上，三个符号一起出现。
  function inLightsGroup(p, win) {
    const box = lightLayout(win);
    if (!box) return false;
    return p.x >= box.x + 8 && p.x <= box.x + 72 && p.y >= box.top + 2 && p.y <= box.top + 26;
  }

  function desktopToScreen(x, y) {
    const rect = canvas.getBoundingClientRect();
    const v = state.view;
    return { x: rect.left + x * v.scale + v.ox, y: rect.top + y * v.scale + v.oy };
  }

  function hideLightHint() {
    const hint = document.getElementById('x11-light-hint');
    if (hint) hint.style.display = 'none';
    if (state.lightHint) {
      state.lightHint = 0;
      requestDraw();
    }
  }

  function showLightHint(win) {
    if (state.lightHint !== win.info.id) { state.lightHint = win.info.id; requestDraw(); }
    let hint = document.getElementById('x11-light-hint');
    if (!hint) {
      hint = document.createElement('div');
      hint.id = 'x11-light-hint';
      hint.innerHTML = '<i>×</i><i>−</i><i>⤢</i>';
      hint.style.cssText =
        'position:fixed;z-index:9;display:none;pointer-events:none;transform-origin:0 0;'
        + 'font:600 9px -apple-system,"SF Pro Text","PingFang SC",sans-serif;'
        + 'color:rgba(255,255,255,.9);text-shadow:0 0 1px rgba(0,0,0,.55);line-height:13px;';
      hint.querySelectorAll('i').forEach((glyph) => {
        glyph.style.cssText = 'display:inline-block;width:13px;margin-right:7px;text-align:center;font-style:normal;';
      });
      document.body.appendChild(hint);
    }
    const box = lightLayout(win);
    if (!box) return;
    const screen = desktopToScreen(box.x + 14, box.top + 7.2);
    const s = state.view.scale;
    hint.style.display = 'flex';
    hint.style.left = `${screen.x}px`;
    hint.style.top = `${screen.y}px`;
    hint.style.transform = `scale(${s})`;
  }

  // 供外部脚本/自动化取交通灯屏幕坐标（真实命中位置，不做坐标推算）。
  window.__pdX11Lights = (id) => {
    const win = state.windows.get(id);
    if (!win) return null;
    const box = lightLayout(win);
    if (!box) return null;
    const out = [];
    for (let i = 0; i < 3; i += 1) {
      out.push(desktopToScreen(box.x + 14 + i * 20 + 6.5, box.top + 8.5 + 6.5));
    }
    return { id, lights: out, scale: state.view.scale };
  };

  function sendWindowOp(win, op) {
    send({ t: 'window_op', id: win.info.id, op });
    if (op === 'close') {
      // 关闭后 Dock 图标要消失，不能因为“记录过最小化”继续挂指示点。
      minimizedX11.delete(win.info.id);
      if (lastX11 && lastX11.delete) lastX11.delete(win.info.id);
      try { refreshDockState(); } catch (err) { /* ignore */ }
      requestDraw();
      return;
    }
    if (op === 'minimize') {
      minimizedX11.set(win.info.id, win.info.title || '窗口');
      // 立刻把对应 Dock 项标成运行中（不等下一帧 scene），保证指示点马上出现。
      try {
        const spec = X11_DOCK.find((it) => it.match.test(`${win.info.class || ''} ${win.info.title || ''}`));
        if (spec) {
          const item = document.querySelector(`.dock-item[data-x11app="${spec.key}"]`);
          if (item) {
            item.hidden = false;
            item.classList.add('running');
            const dot = item.querySelector('.dot');
            if (dot) dot.style.opacity = '1';
          }
        }
      } catch (err) { /* ignore */ }
      state.windows.delete(win.info.id);
      state.focus = 0;
      refreshDockState();
      requestDraw();
    }
  }

  function send(message) {
    if (state.ws && state.ws.readyState === WebSocket.OPEN) {
      state.ws.send(JSON.stringify(message));
    }
  }

  window.__pdMin = () => [...minimizedX11.entries()];

  window.PandaDeskKey = function (id, code, mods) {
    const base = { t: 'input', kind: 'key', window: Number(id) || 0, code: String(code || ''), mods: mods || 0, x: 0, y: 0 };
    send({ ...base, seq: state.seq++, pressed: true });
    setTimeout(() => send({ ...base, seq: state.seq++, pressed: false }), 90);
  };
  window.PandaDeskX11Op = function (id, op) { send({ t: 'window_op', id: Number(id) || 0, op }); };

  function sendInput(kind, win, x, y, extra = {}) {
    send({
      t: 'input',
      seq: state.seq++,
      kind,
      window: win ? win.info.id : 0,
      x: x ?? 0,
      y: y ?? 0,
      ...extra,
    });
  }

  document.addEventListener('pointerleave', () => hideLightHint());
  document.addEventListener('visibilitychange', () => hideLightHint());

  window.addEventListener('pointermove', (event) => {
    if (event.target.closest('#dock, #menubar, #hud')) return;
    const p = desktopPoint(event);

    if (state.drag) {
      const drag = state.drag;
      drag.cur = { x: Math.round(p.x - drag.ox), y: Math.round(p.y - drag.oy) };
      drag.win.local = drag.cur;
      drag.moved =
        drag.moved || Math.abs(p.x - drag.start.x) + Math.abs(p.y - drag.start.y) > 3;
      requestDraw();
      return;
    }

    const hit = hitTest(p);
    const hover = hit ? hit.win.info.id : 0;
    if (hover !== state.hover) {
      state.hover = hover;
      requestDraw();
    }
    if (hit && inLightsGroup(p, hit.win)) showLightHint(hit.win);
    else hideLightHint();
    if (hit) {
      sendInput('move', hit.win, p.x - hit.win.info.x, p.y - hit.win.info.y);
    }
  });

  window.addEventListener('pointerdown', (event) => {
    if (event.target.closest('#dock, #menubar, #hud')) return;
    const p = desktopPoint(event);
    const hit = hitTest(p);
    const hover = hit ? hit.win.info.id : 0;
    if (hover !== state.hover) {
      state.hover = hover;
      requestDraw();
    }
    if (hit) {
      sendInput('move', hit.win, p.x - hit.win.info.x, p.y - hit.win.info.y);
    }
  });

  window.addEventListener('pointerdown', (event) => {
    if (event.target.closest('#dock, #menubar, #hud')) return;
    const p = desktopPoint(event);
    const hit = hitTest(p);
    if (!hit) return;

    const light = lightIndexAt(p, hit.win);
    if (light >= 0) {
      sendWindowOp(hit.win, ['close', 'minimize', 'maximize'][light]);
      return;
    }

    const info = hit.win.info;
    send({ t: 'focus', id: info.id });
    state.focus = info.id;
    setMenuForX11(info);
    markStateDirty();

    if (hit.title) {
      state.drag = {
        win: hit.win,
        ox: p.x - info.x,
        oy: p.y - info.y,
        start: p,
        cur: { x: info.x, y: info.y },
        moved: false,
      };
      hit.win.local = { x: info.x, y: info.y };
      requestDraw();
      return;
    }
    sendInput('down', hit.win, p.x - info.x, p.y - info.y, { button: event.button });
  });

  window.addEventListener('pointerup', (event) => {
    if (event.target.closest('#dock, #menubar, #hud')) return;
    const p = desktopPoint(event);
    if (state.drag) {
      const drag = state.drag;
      state.drag = null;
      if (drag.moved) {
        drag.win.local = null;
        drag.win.info.x = drag.cur.x;
        drag.win.info.y = drag.cur.y;
        drag.win.pending = Date.now() + 600;
        send({ t: 'window_move', id: drag.win.info.id, x: drag.cur.x, y: drag.cur.y });
      } else {
        drag.win.local = null;
      }
      requestDraw();
      return;
    }
    const hit = hitTest(p);
    if (hit && !hit.title) {
      sendInput('up', hit.win, p.x - hit.win.info.x, p.y - hit.win.info.y, {
        button: event.button,
      });
    }
  });

  window.addEventListener(
    'wheel',
    (event) => {
      const p = desktopPoint(event);
      const hit = hitTest(p);
      if (!hit) return;
      sendInput('wheel', hit.win, p.x - hit.win.info.x, p.y - hit.win.info.y, {
        dy: event.deltaY,
      });
    },
    { passive: true },
  );

  const blocked = new Set([
    'Space',
    'Tab',
    'Backspace',
    'ArrowUp',
    'ArrowDown',
    'ArrowLeft',
    'ArrowRight',
  ]);

  window.addEventListener('keydown', (event) => {
    if (blocked.has(event.code)) event.preventDefault();
    const copyCombo = (event.metaKey && event.code === 'KeyC') || (event.ctrlKey && event.shiftKey && event.code === 'KeyC');
    if (copyCombo) {
      event.preventDefault();
      fetch('/api/clipboard').then((r) => (r.ok ? r.text() : Promise.reject())).then((text) => {
        if (text && navigator.clipboard) navigator.clipboard.writeText(text);
        const echoEl = document.getElementById('echo');
        echoEl.hidden = false;
        echoEl.textContent = text ? '已复制到剪贴板' : '没有选中内容';
        setTimeout(() => { echoEl.hidden = true; }, 1800);
      }).catch(() => {});
      return;
    }
    sendInput('key', state.focus ? state.windows.get(state.focus) : null, 0, 0, {
      code: event.code,
      pressed: true,
      mods: (event.ctrlKey ? 1 : 0) | (event.altKey ? 2 : 0) | (event.shiftKey ? 4 : 0) | (event.metaKey ? 8 : 0),
    });
    localEcho(event);
  });

  window.addEventListener('keyup', (event) => {
    sendInput('key', state.focus ? state.windows.get(state.focus) : null, 0, 0, {
      code: event.code,
      pressed: false,
      mods: (event.ctrlKey ? 1 : 0) | (event.altKey ? 2 : 0) | (event.shiftKey ? 4 : 0) | (event.metaKey ? 8 : 0),
    });
  });

  let echo = '';
  function localEcho(event) {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    if (event.code === 'Backspace') {
      echo = echo.slice(0, -1);
    } else if (event.key.length === 1) {
      echo += event.key;
    } else {
      return;
    }
    echoEl.textContent = echo.slice(-24);
  }

  // ---------- 连接 ----------

  let bytesThisSecond = 0;
  let tilesThisSecond = 0;

  function onControl(message) {
    if (message.t === 'welcome') {
      DESK.w = message.width;
      DESK.h = message.height;
      state.tile = message.tile;
      state.ready = true;
      sessionEl.textContent = `会话 ${message.session} · ${DESK.w}×${DESK.h}`;
      requestDraw();
      requestVisibleTiles();
      return;
    }
    if (message.t === 'display') {
      DESK.w = message.width || DESK.w;
      DESK.h = message.height || DESK.h;
      state.quality = {
        scale: message.scale || 1,
        bands: message.bands || 1,
        whole: !!message.whole,
        level: message.level || 'standard',
      };
      applyQualityFilter();
      const cur = document.getElementById('disp-current');
      if (cur) cur.textContent = `${DESK.w} × ${DESK.h} · 60 Hz · sRGB`;
      document.querySelectorAll('#disp-quality button').forEach((b) =>
        b.classList.toggle('active', b.dataset.level === state.quality.level));
      requestDraw();
      requestVisibleTiles();
      return;
    }
    if (message.t === 'stats') {
      const kbps = Math.round(message.kbps || 0);
      const el = document.getElementById('disp-kbps');
      if (el) el.textContent = `${kbps} kbps`;
      return;
    }
    if (message.t === 'scene') {
      applyScene(message);
      return;
    }
    if (message.t === 'pong') {
      rttEl.textContent = `${(performance.now() - message.stamp).toFixed(1)}ms`;
    }
    if (message.t === 'resume') {
      applyResume(message);
      return;
    }
    if (message.t === 'auth') {
      if (message.ok === false && window.PandaUI?.login) window.PandaUI.login();
      return;
    }
  }

  function connect() {
    const scheme = location.protocol === 'https:' ? 'wss' : 'ws';
    const ws = new WebSocket(`${scheme}://${location.host}/ws`);
    state.ws = ws;
    ws.binaryType = 'arraybuffer';

    ws.onopen = () => {
      statusEl.classList.remove('off');
      statusEl.classList.add('on');
      send({
        t: 'hello',
        viewport: [Math.round(window.innerWidth), Math.round(window.innerHeight)],
        dpr: window.devicePixelRatio || 1,
        token: authToken || localStorage.getItem('pandadesk-token') || '',
      });
    };

    ws.onmessage = (event) => {
      if (typeof event.data === 'string') {
        onControl(JSON.parse(event.data));
        return;
      }
      onTile(event.data);
    };

    ws.onclose = () => {
      statusEl.classList.remove('on');
      statusEl.classList.add('off');
      sessionEl.textContent = '连接已断开，重试中…';
      for (const win of state.windows.values()) disposeWindow(win);
      state.windows.clear();
      setTimeout(connect, 800);
    };

    ws.onerror = () => ws.close();
  }

  window.addEventListener('resize', () => {
    requestDraw();
    requestVisibleTiles();
  });

  setInterval(() => {
    fpsEl.textContent = `${tilesThisSecond}`;
    kbpsEl.textContent = `${(bytesThisSecond / 1024).toFixed(0)}KB/s`;
    winEl.textContent = `${state.windows.size}`;
    bytesThisSecond = 0;
    tilesThisSecond = 0;
  }, 1000);

  setInterval(() => {
    send({ t: 'ping', stamp: performance.now() });
  }, 1200);

  const settingsEl = document.getElementById('settings');
  const paneNames = {
    about: '关于本机', users: '用户与群组', appearance: '外观', desktop: '桌面与程序坞',
    displays: '显示器', sound: '声音', network: '网络', keyboard: '键盘', time: '时间与地区',
  };

  function showPane(name) {
    document.getElementById('pane-title').textContent = paneNames[name] || '设置';
    document.querySelectorAll('#settings nav button').forEach((b) => {
      b.classList.toggle('active', b.dataset.pane === name);
    });
    for (const pane of Object.keys(paneNames)) {
      const el = document.getElementById(`pane-${pane}`);
      if (el) el.hidden = pane !== name;
    }
  }

  async function loadSystem() {
    try {
      const info = await fetch('/api/system').then((r) => r.json());
      document.getElementById('sys-os').textContent = info.os;
      document.getElementById('sys-kernel').textContent = info.kernel;
      document.getElementById('sys-host').textContent = info.host;
      document.getElementById('sys-user').textContent = info.user;
      document.getElementById('sys-display').textContent = info.display;
      const hours = Math.floor(info.uptime / 3600);
      const minutes = Math.floor((info.uptime % 3600) / 60);
      document.getElementById('sys-uptime').textContent = `${hours} 小时 ${minutes} 分`;
      document.getElementById('net-host').textContent = info.host;
      document.getElementById('net-rtt').textContent = document.getElementById('rtt').textContent;

      const zones = (typeof Intl.supportedValuesOf === 'function'
        ? Intl.supportedValuesOf('timeZone')
        : ['Asia/Shanghai', 'Asia/Tokyo', 'Europe/London', 'America/New_York', 'UTC']);
      const select = document.getElementById('tz-select');
      if (select.options.length === 0) {
        select.innerHTML = zones.map((z) => `<option value="${z}">${z}</option>`).join('');
      }
      select.value = info.tz;
    } catch (err) {
      console.warn('system info failed', err);
    }
  }

  function revealWindow(win) {
    win.dataset.space = String(activeSpace);
    win.classList.remove('space-hidden');
    win.hidden = false;
    win.classList.remove('appearing');
    win.dataset.minimized = '0';
    win.classList.remove('minimized');
    MINIMIZED.delete(win);
    void win.offsetWidth;
    win.classList.add('appearing');
    if (typeof focusDeskWindow === 'function') focusDeskWindow(win);
  }

  function bounceDock(app) {
    const item = document.querySelector(`.dock-item[data-app="${app}"]`);
    if (!item) return;
    item.classList.remove('bouncing');
    void item.offsetWidth;
    item.classList.add('bouncing');
  }

  function setupHud() {
    const hud = document.getElementById('hud');
    let saved = { visible: true, left: null, top: null };
    try { saved = { ...saved, ...JSON.parse(localStorage.getItem('pandadesk-hud') || '{}') }; } catch (err) { /* ignore */ }
    const apply = () => {
      hud.hidden = !saved.visible;
      if (saved.left !== null && saved.top !== null) {
        hud.style.left = `${saved.left}px`;
        hud.style.top = `${saved.top}px`;
        hud.style.right = 'auto';
        hud.style.bottom = 'auto';
      } else {
        hud.style.left = '';
        hud.style.top = '';
        hud.style.right = '';
        hud.style.bottom = '';
      }
      const toggle = document.getElementById('hud-toggle');
      if (toggle) toggle.checked = saved.visible;
      try { localStorage.setItem('pandadesk-hud', JSON.stringify(saved)); } catch (err) { /* ignore */ }
    };
    apply();
    document.getElementById('hud-toggle')?.addEventListener('change', (event) => {
      saved.visible = event.target.checked;
      apply();
    });
    document.getElementById('hud-reset')?.addEventListener('click', () => {
      saved.left = null; saved.top = null;
      apply();
    });
    hud.addEventListener('pointerdown', (event) => {
      if (event.target.closest('b')) return;
      const start = { x: event.clientX, y: event.clientY, left: hud.offsetLeft, top: hud.offsetTop };
      hud.classList.add('dragging');
      hud.setPointerCapture(event.pointerId);
      const move = (ev) => {
        saved.left = Math.max(0, start.left + ev.clientX - start.x);
        saved.top = Math.max(28, start.top + ev.clientY - start.y);
        hud.style.left = `${saved.left}px`;
        hud.style.top = `${saved.top}px`;
        hud.style.right = 'auto';
        hud.style.bottom = 'auto';
      };
      const up = () => {
        hud.classList.remove('dragging');
        hud.removeEventListener('pointermove', move);
        hud.removeEventListener('pointerup', up);
        apply();
      };
      hud.addEventListener('pointermove', move);
      hud.addEventListener('pointerup', up);
    });
  }

  function openSettings() {
    revealWindow(settingsEl);
    settingsEl.style.zIndex = ++domZ;
    setMenuBar('系统设置', ['文件', '编辑', '显示', '窗口', '帮助']);
    bounceDock('system-preferences');
    showPane('about');
    loadSystem();
    loadDisplayPanel();
  }

  // 显示器面板：分辨率档位 + 清晰度 + 实时带宽，数据来自 /api/display/*。
  async function loadDisplayPanel() {
    try {
      const [modes, quality] = await Promise.all([
        fetch('/api/display/modes').then((r) => r.json()),
        fetch('/api/display/quality').then((r) => r.json()),
      ]);
      const sel = document.getElementById('disp-modes');
      if (sel && sel.options.length === 0) {
        sel.innerHTML = (modes.modes || []).map((m) =>
          `<option value="${m.w}x${m.h}">${m.w} × ${m.h}</option>`).join('');
      }
      if (sel && modes.current) sel.value = `${modes.current.w}x${modes.current.h}`;
      if (quality && quality.level) {
        state.quality = { scale: quality.scale || 1, whole: state.quality.whole, level: quality.level };
        document.querySelectorAll('#disp-quality button').forEach((b) =>
          b.classList.toggle('active', b.dataset.level === quality.level));
      }
      const cur = document.getElementById('disp-current');
      if (cur && modes.current) cur.textContent = `${modes.current.w} × ${modes.current.h} · 60 Hz · sRGB`;
    } catch (err) { /* 面板离线时保留默认值 */ }
  }

  function setupSettings() {
    document.querySelectorAll('#settings .settings-side nav button').forEach((button) => {
      button.addEventListener('click', () => showPane(button.dataset.pane));
    });
    window.addEventListener('keydown', (event) => {
      if (event.key === 'Escape' && !document.getElementById('settings').hidden) {
        document.getElementById('settings').hidden = true;
        setMenuBar('访达');
      }
    });

    // 外观
    document.querySelectorAll('.mode-card').forEach((button) => {
      button.addEventListener('click', () => {
        const mode = button.dataset.mode;
        applyTheme(mode === 'auto' ? (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light') : mode);
        document.querySelectorAll('.mode-card').forEach((b) => b.classList.toggle('active', b === button));
        try { localStorage.setItem('pandadesk-theme-mode', mode); } catch (err) { /* ignore */ }
      });
    });
    document.querySelectorAll('.accent').forEach((button) => {
      button.addEventListener('click', () => {
        document.documentElement.style.setProperty('--accent', button.dataset.accent);
        document.querySelectorAll('.accent').forEach((b) => b.classList.toggle('active', b === button));
        try { localStorage.setItem('pandadesk-accent', button.dataset.accent); } catch (err) { /* ignore */ }
      });
    });
    document.querySelectorAll('.wall').forEach((button) => {
      button.addEventListener('click', () => applyWallpaper(button.dataset.wall));
    });

    // 程序坞
    const dock = document.getElementById('dock');
    const size = document.getElementById('dock-size');
    size.addEventListener('input', () => {
      dock.style.setProperty('--dock-size', `${size.value}px`);
      document.getElementById('dock-size-val').textContent = size.value;
      try { localStorage.setItem('pandadesk-dock-size', size.value); } catch (err) { /* ignore */ }
    });
    document.getElementById('dock-magnify').addEventListener('change', (event) => {
      dock.classList.toggle('no-magnify', !event.target.checked);
      try { localStorage.setItem('pandadesk-dock-magnify', event.target.checked ? '1' : '0'); } catch (err) { /* ignore */ }
    });
    document.getElementById('dock-autohide').addEventListener('change', (event) => {
      dock.classList.toggle('autohide', event.target.checked);
      try { localStorage.setItem('pandadesk-dock-autohide', event.target.checked ? '1' : '0'); } catch (err) { /* ignore */ }
    });
    document.getElementById('menu-24h').addEventListener('change', (event) => {
      try { localStorage.setItem('pandadesk-24h', event.target.checked ? '1' : '0'); } catch (err) { /* ignore */ }
      document.getElementById('clock').dataset.h24 = event.target.checked ? '1' : '0';
    });

    // 显示器
    const bright = document.getElementById('brightness');
    const applyBright = () => {
      const value = Number(bright.value);
      const dim = document.getElementById('dim-layer');
      dim.style.opacity = String((100 - value) / 260);
      document.getElementById('brightness-val').textContent = `${value}%`;
    };
    bright.addEventListener('input', applyBright);
    bright.addEventListener('change', () => { try { localStorage.setItem('pandadesk-brightness', bright.value); } catch (err) { /* ignore */ } });
    document.getElementById('nightshift').addEventListener('change', (event) => {
      document.getElementById('dim-layer').classList.toggle('warm', event.target.checked);
      try { localStorage.setItem('pandadesk-nightshift', event.target.checked ? '1' : '0'); } catch (err) { /* ignore */ }
    });

    // 分辨率档位：POST /api/display/set，服务端切换后经 WS display 消息回推视口。
    const modeSel = document.getElementById('disp-modes');
    modeSel?.addEventListener('change', async (event) => {
      const [w, h] = event.target.value.split('x').map(Number);
      if (!w || !h) return;
      const status = document.getElementById('disp-mode-hint');
      if (status) status.textContent = '正在切换虚拟屏幕…';
      const res = await fetch('/api/display/set', {
        method: 'POST', headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ w, h }),
      });
      const data = await res.json().catch(() => ({}));
      if (status) {
        status.textContent = res.ok
          ? `已切换到 ${w} × ${h}（${data.method === 'xvfb' ? '重建屏幕' : 'RandR'}）`
          : (data.error || '切换失败，请稍后重试');
      }
    });

    // 清晰度分段控件：标准 / 高清 / 超清。
    document.querySelectorAll('#disp-quality button').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const level = btn.dataset.level;
        const res = await fetch('/api/display/quality', {
          method: 'POST', headers: { 'content-type': 'application/json' },
          body: JSON.stringify({ level }),
        });
        if (res.ok) {
          document.querySelectorAll('#disp-quality button').forEach((b) => b.classList.toggle('active', b === btn));
        }
      });
    });

    // 声音
    const volume = document.getElementById('volume');
    volume.addEventListener('input', () => {
      document.getElementById('volume-val').textContent = `${volume.value}%`;
      try { localStorage.setItem('pandadesk-volume', volume.value); } catch (err) { /* ignore */ }
    });
    document.getElementById('sound-test').addEventListener('click', () => beep());
    document.getElementById('ui-sound').addEventListener('change', (event) => {
      try { localStorage.setItem('pandadesk-ui-sound', event.target.checked ? '1' : '0'); } catch (err) { /* ignore */ }
    });

    // 网络
    document.getElementById('net-test').addEventListener('click', async () => {
      const status = document.getElementById('net-status');
      status.textContent = '测试中…';
      const res = await fetch('/api/store/ping', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ url: 'http://archive.ubuntu.com/ubuntu/dists/jammy/Release' }) });
      status.textContent = res.ok ? `archive.ubuntu.com TTFB ${await res.text()} ms` : '不可达';
    });
    document.getElementById('wifi-toggle').addEventListener('change', (event) => {
      try { localStorage.setItem('pandadesk-wifi', event.target.checked ? '1' : '0'); } catch (err) { /* ignore */ }
      takeNotification('网络', event.target.checked ? 'Wi-Fi 已打开' : 'Wi-Fi 已关闭', 'PandaDesk-NAT');
    });

    // 用户
    const userName = document.getElementById('user-name');
    userName.addEventListener('change', () => {
      const name = userName.value.trim() || window.PD_USER || '账户';
      document.querySelector('#settings .settings-side b').textContent = name;
      const storeUser = document.querySelector('.store-user b');
      if (storeUser) storeUser.textContent = name;
      try { localStorage.setItem('pandadesk-user-name', name); } catch (err) { /* ignore */ }
    });

    // 键盘
    document.getElementById('keys-toggle').addEventListener('change', (event) => {
      shortcutsEnabled = event.target.checked;
      try { localStorage.setItem('pandadesk-shortcuts', event.target.checked ? '1' : '0'); } catch (err) { /* ignore */ }
    });

    // 时间
    document.getElementById('tz-select').addEventListener('change', async (event) => {
      const zone = event.target.value;
      const status = document.getElementById('tz-status');
      status.textContent = '正在应用…';
      const res = await fetch('/api/timezone', {
        method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ zone }),
      });
      status.textContent = res.ok ? `已切换到 ${zone}` : '切换失败，需要服务器权限';
      if (res.ok) loadSystem();
    });

    setInterval(() => {
      const now = document.getElementById('tz-now');
      if (now) now.textContent = new Date().toLocaleString('zh-CN', { hour12: false });
    }, 1000);
  }

  let shortcutsEnabled = true;

  function applyWallpaper(name) {
    const layer = document.getElementById('wallpaper-layer');
    const map = { ventura: 'grad-ventura', sonoma: 'grad-sonoma', graphite: 'grad-graphite' };
    if (name === 'default') {
      layer.hidden = true;
      layer.className = '';
    } else {
      layer.hidden = false;
      layer.className = map[name] || 'grad-ventura';
    }
    document.querySelectorAll('.wall').forEach((b) => b.classList.toggle('active', b.dataset.wall === name));
    try { localStorage.setItem('pandadesk-wallpaper', name); } catch (err) { /* ignore */ }
  }

  function beep() {
    try {
      const ctx = new (window.AudioContext || window.webkitAudioContext)();
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      const volume = Number(document.getElementById('volume')?.value || 60) / 100;
      osc.type = 'sine';
      osc.frequency.value = 880;
      gain.gain.value = 0.08 * volume;
      osc.connect(gain); gain.connect(ctx.destination);
      osc.start();
      osc.stop(ctx.currentTime + 0.18);
    } catch (err) { /* ignore */ }
  }

  function restoreSettingsPrefs() {
    try {
      const mode = localStorage.getItem('pandadesk-theme-mode');
      if (mode) {
        document.querySelectorAll('.mode-card').forEach((b) => b.classList.toggle('active', b.dataset.mode === mode));
      }
      const accent = localStorage.getItem('pandadesk-accent');
      if (accent) {
        document.documentElement.style.setProperty('--accent', accent);
        document.querySelectorAll('.accent').forEach((b) => b.classList.toggle('active', b.dataset.accent === accent));
      }
      applyWallpaper(localStorage.getItem('pandadesk-wallpaper') || 'default');
      const dockSize = localStorage.getItem('pandadesk-dock-size');
      if (dockSize) {
        document.getElementById('dock').style.setProperty('--dock-size', `${dockSize}px`);
        const input = document.getElementById('dock-size'); if (input) { input.value = dockSize; document.getElementById('dock-size-val').textContent = dockSize; }
      }
      if (localStorage.getItem('pandadesk-dock-magnify') === '0') {
        document.getElementById('dock').classList.add('no-magnify');
        document.getElementById('dock-magnify').checked = false;
      }
      if (localStorage.getItem('pandadesk-dock-autohide') === '1') {
        document.getElementById('dock').classList.add('autohide');
        document.getElementById('dock-autohide').checked = true;
      }
      if (localStorage.getItem('pandadesk-24h') === '1') {
        document.getElementById('clock').dataset.h24 = '1';
        document.getElementById('menu-24h').checked = true;
      }
      const bright = localStorage.getItem('pandadesk-brightness');
      if (bright) {
        document.getElementById('brightness').value = bright;
        document.getElementById('brightness-val').textContent = `${bright}%`;
        document.getElementById('dim-layer').style.opacity = String((100 - Number(bright)) / 260);
      }
      if (localStorage.getItem('pandadesk-nightshift') === '1') {
        document.getElementById('nightshift').checked = true;
        document.getElementById('dim-layer').classList.add('warm');
      }
      const volume = localStorage.getItem('pandadesk-volume');
      if (volume) { document.getElementById('volume').value = volume; document.getElementById('volume-val').textContent = `${volume}%`; }
      if (localStorage.getItem('pandadesk-ui-sound') === '0') document.getElementById('ui-sound').checked = false;
      if (localStorage.getItem('pandadesk-wifi') === '0') document.getElementById('wifi-toggle').checked = false;
      if (localStorage.getItem('pandadesk-shortcuts') === '0') { shortcutsEnabled = false; document.getElementById('keys-toggle').checked = false; }
      const name = localStorage.getItem('pandadesk-user-name');
      if (name) {
        document.getElementById('user-name').value = name;
        document.querySelector('#settings .settings-side b').textContent = name;
        const storeUser = document.querySelector('.store-user b');
        if (storeUser) storeUser.textContent = name;
      }
    } catch (err) { /* ignore */ }
  }

  function setupChrome() {
    const clock = document.getElementById('clock');
    const tick = () => {
      const now = new Date();
      const week = '日一二三四五六'[now.getDay()];
      clock.textContent = `${now.getMonth() + 1}月${now.getDate()}日 周${week} ${String(now.getHours()).padStart(2, '0')}:${String(now.getMinutes()).padStart(2, '0')}`;
    };
    tick();
    setInterval(tick, 30000);

    const dock = document.getElementById('dock');
    let dockDrag = null;

    function applyDockPos(pos) {
      dock.classList.remove('side-left', 'side-right');
      if (pos === 'left') dock.classList.add('side-left');
      if (pos === 'right') dock.classList.add('side-right');
      document.querySelectorAll('.dock-pos button').forEach((b) => b.classList.toggle('active', b.dataset.pos === pos));
      try { localStorage.setItem('pandadesk-dock-pos', pos); } catch (err) { /* ignore */ }
    }

    document.querySelectorAll('.dock-pos button').forEach((button) => {
      button.addEventListener('click', () => applyDockPos(button.dataset.pos));
    });
    try {
      const order = JSON.parse(localStorage.getItem('pandadesk-dock-order') || '[]');
      order.forEach((app) => {
        const item = dock.querySelector(`.dock-item[data-app="${app}"]`);
        if (item) dock.appendChild(item);
      });
    } catch (err) { /* ignore */ }
    let dockPos = 'bottom';
    if (location.search.includes('dock=left')) dockPos = 'left';
    else if (location.search.includes('dock=right')) dockPos = 'right';
    else { try { dockPos = localStorage.getItem('pandadesk-dock-pos') || 'bottom'; } catch (err) { /* ignore */ } }
    applyDockPos(dockPos);

    function dockIconFor(app) {
      const source = document.querySelector(`.desk-icon[data-open="${app}"]`);
      if (!source) return null;
      const img = source.querySelector('img');
      const em = source.querySelector('em');
      return img ? img.cloneNode(true) : (em ? em.cloneNode(true) : null);
    }

    function magnifyDock(event) {
      if (dock.classList.contains('no-magnify')) return;
      const vertical = dock.classList.contains('side-left') || dock.classList.contains('side-right');
      const pointer = vertical ? event.clientY : event.clientX;
      dock.querySelectorAll('.dock-item').forEach((item) => {
        if (item.classList.contains('dragging')) return;
        const rect = item.getBoundingClientRect();
        const center = vertical ? rect.top + rect.height / 2 : rect.left + rect.width / 2;
        const distance = Math.abs(pointer - center);
        const weight = Math.max(0, 1 - distance / 130);
        const scale = 1 + weight * 0.42;
        const lift = weight * 10;
        item.style.transform = vertical
          ? `translateX(${-lift}px) scale(${scale})`
          : `translateY(${-lift}px) scale(${scale})`;
      });
    }

    function resetDockMagnify() {
      dock.querySelectorAll('.dock-item').forEach((item) => { item.style.transform = ''; });
    }

    dock.addEventListener('pointermove', magnifyDock);
    if (location.search.includes('hoverdock')) {
      setTimeout(() => {
        const r = dock.querySelector('.dock-item').getBoundingClientRect();
        magnifyDock({ clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 });
      }, 1200);
    }
    dock.addEventListener('pointerleave', resetDockMagnify);

    function addToDock(app) {
      if (dock.querySelector(`.dock-item[data-app="${app}"]`)) return;
      const item = document.createElement('div');
      item.className = 'dock-item added';
      item.dataset.app = app;
      item.title = app === 'mousepad' ? '文本编辑器' : app;
      const icon = dockIconFor(app);
      if (icon) item.appendChild(icon);
      else item.textContent = app[0].toUpperCase();
      const dot = document.createElement('i');
      dot.className = 'dot';
      item.appendChild(dot);
      dock.appendChild(item);
      item.addEventListener('pointerdown', (event) => {
        if (event.button !== 0) return;
        dockDrag = { item, startX: event.clientX, moved: false };
        item.classList.add('dragging');
        item.setPointerCapture(event.pointerId);
      });
      item.addEventListener('click', (event) => {
        event.preventDefault();
        if (dockDrag && dockDrag.moved) return;
        bounceDock(app);
        runDesktopApp(app);
      });
    }

    function dockClick(item) {
      const x11Key = item.dataset.x11app;
      if (x11Key) {
        const spec = X11_DOCK.find((s2) => s2.key === x11Key);
        if (!spec) return;
        const live = x11WindowsOf(spec.match);
        if (live.length) {
          const win = live[live.length - 1];
          send({ t: 'window_op', id: win.info.id, op: 'minimize' });
          minimizedX11.set(win.info.id, win.info.title || spec.name);
          state.windows.delete(win.info.id);
          if (state.focus === win.info.id) state.focus = 0;
          refreshDockState();
          requestDraw();
          return;
        }
        const ids = [...minimizedX11.keys()];
        if (ids.length) {
          const id = ids[ids.length - 1];
          minimizedX11.delete(id);
          send({ t: 'window_op', id, op: 'minimize' });
          bounceDock('terminal');
          return;
        }
        return;
      }
      const app = item.dataset.app;
      // 有最小化的 DOM 窗口：点击 Dock 先还原它（真机行为）
      const minimized = domWindows().filter(
        (w) => winAppId(w) === app && w.dataset.minimized === '1',
      );
      if (minimized.length) {
        const target = minimized[minimized.length - 1];
        restoreDeskWindow(target);
        bounceDock(app);
        return;
      }
      if (app === 'terminal') {
        const term = [...state.windows.values()].find((w) => /Terminal|终端/i.test(w.info.title));
        if (term) {
          send({ t: 'focus', id: term.info.id });
          state.focus = term.info.id;
          requestDraw();
          return;
        }
        if (minimizedX11.size) {
          const ids = [...minimizedX11.keys()];
          const id = ids[ids.length - 1];
          minimizedX11.delete(id);
          send({ t: 'window_op', id, op: 'minimize' });
          bounceDock('terminal');
          return;
        }
      }
      if (app === 'system-preferences') {
        openSettings();
      } else if (app === 'appstore') {
        openStore();
      } else if (app === 'finder') {
        openFinder();
      } else if (app === 'safari') {
        openSafari();
      } else if (app === 'launchpad') {
        openLaunchpad();
      } else if (app === 'notes') {
        openNotes();
      } else if (app === 'reminders') {
        openRems();
      } else {
        runDesktopApp(app);
      }
    }

    function animateReorder(before) {
      try {
        const order = [...dock.querySelectorAll('.dock-item')].map((el) => el.dataset.app);
        localStorage.setItem('pandadesk-dock-order', JSON.stringify(order));
      } catch (err) { /* ignore */ }
      dock.querySelectorAll('.dock-item').forEach((item) => {
        const prev = before.get(item);
        if (!prev) return;
        const now = item.getBoundingClientRect();
        const dx = prev.left - now.left;
        if (Math.abs(dx) < 1) return;
        item.style.transition = 'none';
        item.style.transform = `translateX(${dx}px)`;
        requestAnimationFrame(() => {
          item.style.transition = 'transform .26s cubic-bezier(.2,.8,.2,1)';
          item.style.transform = '';
        });
      });
    }

    function bindDockItem(item) {
      if (item.dataset.bound === '1') return;
      item.dataset.bound = '1';
      item.addEventListener('pointerdown', (event) => {
        if (event.button !== 0) return;
        dockDrag = { item, startX: event.clientX, moved: false };
        item.classList.add('dragging');
        if (item.setPointerCapture) item.setPointerCapture(event.pointerId);
      });
      item.addEventListener('pointermove', (event) => {
        if (!dockDrag || dockDrag.item !== item) return;
        const dx = event.clientX - dockDrag.startX;
        if (Math.abs(dx) > 4) dockDrag.moved = true;
        item.style.transform = `translateX(${dx}px) scale(1.14)`;
      });
      item.addEventListener('pointerup', (event) => {
        if (!dockDrag || dockDrag.item !== item) return;
        const before = new Map([...dock.querySelectorAll('.dock-item')].map((el) => [el, el.getBoundingClientRect()]));
        item.style.transform = '';
        item.classList.remove('dragging');
        if (dockDrag.moved) {
          const target = [...dock.querySelectorAll('.dock-item')].find((el) => {
            if (el === item) return false;
            const r = el.getBoundingClientRect();
            return event.clientX >= r.left && event.clientX <= r.right;
          });
          if (target) {
            const r = target.getBoundingClientRect();
            if (event.clientX > r.left + r.width / 2) target.after(item); else target.before(item);
          } else if (event.clientX > dock.getBoundingClientRect().right) {
            dock.appendChild(item);
          }
          animateReorder(before);
        } else {
          dockClick(item);
        }
        dockDrag = null;
      });
      item.addEventListener('click', (event) => {
        event.preventDefault();
      });
    }
    document.querySelectorAll('.dock-item').forEach(bindDockItem);
    window.__pdBindDockItem = bindDockItem;
    refreshDockState();

  }

  function syncDock() {
    refreshDockState();
  }


  const storeEl = document.getElementById('store');
  const storeState = { loaded: false, apps: [], detail: null, job: null, query: '' };

  function openStore(tab) {
    revealWindow(storeEl);
    setMenuBar('App Store', ['文件', '编辑', '显示', '窗口', '帮助']);
    bounceDock('appstore');
    storeEl.style.zIndex = ++domZ;
    if (tab) switchStoreTab(tab);
    if (!storeState.loaded) {
      storeState.loaded = true;
      loadCatalog('');
      loadSources();
      loadUpdates();
      refreshDesktopIcons();
    }
  }

  function switchStoreTab(tab) {
    storeState.tab = tab;
    document.querySelectorAll('#store .store-side nav button').forEach((b) => b.classList.toggle('active', b.dataset.tab === tab));
    const titles = { discover: '精选', search: '搜索', installed: '已安装', updates: '更新', sources: '软件源' };
    document.getElementById('store-title').textContent = titles[tab] || '精选';
    ['discover', 'installed', 'updates', 'sources', 'detail'].forEach((name) => {
      document.getElementById(`store-${name}`).hidden = name !== tab;
    });
    if (tab === 'installed') loadInstalled();
    if (tab === 'updates') loadUpdates();
    if (tab === 'search') setTimeout(() => document.getElementById('store-search').focus(), 30);
  }

  const iconFallback = "this.onerror=null;this.src='/icons/appstore'";

  function appCard(app) {
    const installed = app.installed;
    return `<div class="app-card" data-id="${escHtml(app.id)}">
      <img src="${escHtml(app.icon)}" alt="" onerror="${iconFallback}">
      <div class="card-copy"><b>${escHtml(app.name)}</b><small>${escHtml(app.summary || '')}</small></div>
      <span class="get ${installed ? 'installed' : ''}">${installed ? '已安装' : (app.installable ? '获取' : '目录')}</span>
    </div>`;
  }

  function bindCards(root) {
    root.querySelectorAll('.app-card').forEach((card) => {
      card.addEventListener('click', () => showDetail(card.dataset.id));
    });
  }

  async function loadCatalog(q) {
    storeState.query = q || '';
    const grid = document.getElementById('app-grid');
    const note = document.getElementById('store-note');
    note.textContent = q ? `“${q}” 的搜索结果` : '按真实安装量排序的 Flathub 目录';
    grid.innerHTML = '<p class="hint">正在读取 Flathub / apt 元数据…</p>';
    try {
      const data = await fetch(`/api/store/catalog?q=${encodeURIComponent(q || '')}`).then((r) => r.json());
      storeState.apps = data.apps || [];
      if (!storeState.apps.length) { grid.innerHTML = '<p class="hint">没有找到可安装的应用</p>'; renderHero(); return; }
      grid.innerHTML = storeState.apps.map(appCard).join('');
      bindCards(grid);
      renderHero();
    } catch (err) { grid.innerHTML = '<p class="hint">目录读取失败，检查网络后重试</p>'; }
  }

  function renderHero() {
    const hero = document.getElementById('store-hero');
    const app = storeState.apps[0];
    if (!app) { hero.innerHTML = ''; hero.hidden = true; return; }
    hero.hidden = false;
    hero.innerHTML = `<img src="${escHtml(app.icon)}" alt="" onerror="${iconFallback}">
      <div class="hero-copy"><small>编辑推荐 · ${escHtml(app.developer || app.source)}</small><b>${escHtml(app.name)}</b><p>${escHtml(app.summary || '')}</p></div>
      <button class="buy-btn ${app.installed ? 'installed' : ''}">${app.installed ? '已安装' : (app.installable ? '获取' : '查看')}</button>`;
    hero.querySelector('.buy-btn').addEventListener('click', () => showDetail(app.id));
  }

  function sanitizeHtml(html) {
    const doc = new DOMParser().parseFromString(`<div>${html || ''}</div>`, 'text/html');
    const root = doc.body.firstChild;
    root.querySelectorAll('script, style, iframe, img, video').forEach((el) => el.remove());
    root.querySelectorAll('*').forEach((el) => {
      [...el.attributes].forEach((attr) => { if (!['href', 'title'].includes(attr.name)) el.removeAttribute(attr.name); });
    });
    return root.innerHTML;
  }

  async function showDetail(id) {
    const found = storeState.apps.find((a) => a.id === id);
    let app = found;
    try {
      app = await fetch(`/api/store/app/${encodeURIComponent(id)}`).then((r) => r.json());
    } catch (err) { /* keep light object */ }
    storeState.detail = app;
    switchStoreTab('detail');
    const pane = document.getElementById('store-detail');
    const shots = (app.screenshots || []).map((url) => `<img src="${escHtml(url)}" alt="" loading="lazy">`).join('');
    const installs = app.installs ? `<div><small>近 30 天安装</small><b>${Number(app.installs).toLocaleString()} 次</b></div>` : '';
    pane.innerHTML = `<button class="detail-back">‹ 返回</button>
      <div class="detail-top">
        <img src="${escHtml(app.icon)}" alt="" onerror="${iconFallback}">
        <div class="detail-copy"><h3>${escHtml(app.name)}</h3><div class="dev">${escHtml(app.developer || '')}${app.repo ? ' · ' + escHtml(app.repo) : ''}</div><p class="sum">${escHtml(app.summary || '')}</p></div>
        <div class="detail-actions"><button class="buy-btn" id="detail-buy"></button><small class="hint" id="detail-buy-note"></small></div>
      </div>
      <div class="detail-meta">
        <div><small>版本</small><b>${escHtml(app.version || '—')}</b></div>
        <div><small>大小</small><b>${escHtml(app.size || '—')}</b></div>
        <div><small>来源</small><b>${escHtml(app.source === 'apt' ? 'Ubuntu apt' : (app.pkg ? 'Flathub · apt 安装' : 'Flathub 目录'))}</b></div>
        ${installs}
      </div>
      ${shots ? `<div class="shots">${shots}</div>` : ''}
      <div class="detail-desc">${app.description ? sanitizeHtml(app.description) : '<p>' + escHtml(app.summary || '暂无描述') + '</p>'}</div>
      <div id="install-area"></div>`;
    pane.querySelector('.detail-back').addEventListener('click', () => switchStoreTab('discover'));
    pane.querySelector('.detail-back').addEventListener('click', () => {}, { once: true });
    const buy = pane.querySelector('#detail-buy');
    const note = pane.querySelector('#detail-buy-note');
    const setBuy = () => {
      if (!app.installable) { buy.textContent = '仅目录'; buy.className = 'buy-btn remote'; buy.disabled = true; note.textContent = 'Flathub 目录项，apt 暂无可安装包'; return; }
      if (app.installed) { buy.textContent = '卸载'; buy.className = 'buy-btn installed'; note.textContent = '已安装到此工作站'; }
      else { buy.textContent = '获取'; buy.className = 'buy-btn'; note.textContent = app.pkg ? `apt-get install ${app.pkg}` : ''; }
    };
    setBuy();
    buy.addEventListener('click', () => {
      if (!app.installable) return;
      if (app.installed) uninstallApp(app);
      else installApp(app);
    });
  }

  async function installApp(app) {
    const area = document.getElementById('install-area');
    if (!area) return;
    const buy = document.getElementById('detail-buy');
    buy.disabled = true;
    buy.textContent = '正在安装…';
    area.innerHTML = `<div class="progress-track"><i id="inst-bar"></i></div><div class="install-log" id="inst-log">正在请求 apt…</div>`;
    setTimeout(() => { const lg = document.getElementById('inst-log'); (lg || area).scrollIntoView({ block: 'center', behavior: 'smooth' }); }, 300);
    takeNotification('App Store', `${app.name} 开始安装`, 'apt-get 将在后台拉取软件包');
    try {
      const res = await fetch('/api/store/install', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ pkg: app.pkg }) }).then((r) => r.json());
      if (res.already) {
        area.innerHTML = '<div class="install-log"><b>已经安装</b>，正在刷新桌面…</div>';
        refreshDesktopIcons(); loadInstalled();
        return;
      }
      pollJob(res.job, app, area);
    } catch (err) {
      area.innerHTML = '<div class="install-log">安装请求失败</div>';
      buy.disabled = false; buy.textContent = '重试';
    }
  }

  async function pollJob(jobId, app, area) {
    const log = () => document.getElementById('inst-log');
    const bar = () => document.getElementById('inst-bar');
    let tick = 0;
    const step = async () => {
      tick += 1;
      let data;
      try { data = await fetch(`/api/store/job/${encodeURIComponent(jobId)}`).then((r) => r.json()); }
      catch (err) { setTimeout(step, 900); return; }
      if (log()) log().textContent = data.lines.slice(-14).join('\n');
      if (log()) log().scrollTop = log().scrollHeight;
      if (bar()) bar().style.width = data.done ? '100%' : `${Math.min(92, 12 + tick * 7)}%`;
      if (!data.done) { setTimeout(step, 900); return; }
      const buy = document.getElementById('detail-buy');
      if (data.ok) {
        if (log()) log().innerHTML = data.lines.slice(-6).map((l) => escHtml(l)).join('\n') + '\n<b>安装完成，已注册到启动台与桌面</b>';
        if (buy) { buy.textContent = '卸载'; buy.className = 'buy-btn installed'; buy.disabled = false; }
        app.installed = true;
        takeNotification('App Store', `${app.name} 安装完成`, '图标已添加到桌面与启动台');
        refreshDesktopIcons();
        loadUpdates();
        const grid = document.getElementById('app-grid');
        const card = grid.querySelector(`[data-id="${CSS.escape(app.id)}"]`);
        if (card) { const g = card.querySelector('.get'); g.textContent = '已安装'; g.classList.add('installed'); }
      } else {
        if (log()) log().innerHTML = escHtml(data.lines.slice(-8).join('\n')) + '\n<b style="color:#ff7b72">安装失败</b>';
        if (buy) { buy.textContent = '重试'; buy.disabled = false; }
      }
    };
    setTimeout(step, 500);
  }

  async function uninstallApp(app) {
    const area = document.getElementById('install-area');
    area.innerHTML = '<div class="install-log">正在卸载…</div>';
    const res = await fetch('/api/store/remove', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ pkg: app.pkg }) }).then((r) => r.json());
    const jobId = res.job;
    const step = async () => {
      const data = await fetch(`/api/store/job/${encodeURIComponent(jobId)}`).then((r) => r.json());
      if (area.firstChild) area.firstChild.textContent = data.lines.slice(-12).join('\n');
      if (!data.done) return setTimeout(step, 900);
      app.installed = false;
      const buy = document.getElementById('detail-buy');
      if (buy) { buy.textContent = '获取'; buy.className = 'buy-btn'; buy.disabled = false; }
      refreshDesktopIcons(); loadInstalled();
      takeNotification('App Store', `${app.name} 已卸载`, '桌面快捷方式已移除');
    };
    setTimeout(step, 900);
  }

  async function loadInstalled() {
    const grid = document.getElementById('installed-grid');
    const note = document.getElementById('installed-note');
    grid.innerHTML = '<p class="hint">正在读取已安装应用…</p>';
    try {
      const data = await fetch('/api/desktop/apps').then((r) => r.json());
      note.textContent = `${data.apps.length} 个桌面应用`;
      if (!data.apps.length) { grid.innerHTML = '<p class="hint">没有已安装的桌面应用</p>'; return; }
      grid.innerHTML = data.apps.map((app) => `
        <div class="app-card" data-desk="${escHtml(app.path)}">
          <img src="${escHtml(app.icon)}" alt="" onerror="${iconFallback}">
          <div class="card-copy"><b>${escHtml(app.name)}</b><small>${escHtml(app.comment || app.exec)}</small></div>
        </div>`).join('');
      grid.querySelectorAll('.app-card').forEach((card) => {
        card.addEventListener('dblclick', () => launchDesktopFile(card.dataset.desk));
      });
      grid.dataset.ready = '1';
    } catch (err) { grid.innerHTML = '<p class="hint">读取失败</p>'; }
  }

  async function loadUpdates() {
    try {
      const data = await fetch('/api/store/updates').then((r) => r.json());
      const badge = document.getElementById('upd-count');
      badge.textContent = data.count;
      badge.hidden = data.count === 0;
      const list = document.getElementById('updates-list');
      document.getElementById('updates-note').textContent = data.count ? `${data.count} 个软件包可更新` : '所有软件包均为最新';
      list.innerHTML = data.count
        ? data.packages.slice(0, 30).map((p) => `<div class="updates-row"><b>${escHtml(p.name)}</b><small>${escHtml(p.pkg)} → ${escHtml(p.version || '')}</small><button data-upd="${escHtml(p.pkg)}">更新</button></div>`).join('')
        : '<p class="hint">没有可用更新</p>';
      list.querySelectorAll('[data-upd]').forEach((btn) => {
        btn.addEventListener('click', async () => {
          btn.disabled = true; btn.textContent = '更新中…';
          const res = await fetch('/api/store/install', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ pkg: btn.dataset.upd }) }).then((r) => r.json());
          if (res.already) { loadUpdates(); return; }
          const poll = async () => {
            const data2 = await fetch(`/api/store/job/${res.job}`).then((r) => r.json());
            if (!data2.done) return setTimeout(poll, 900);
            btn.textContent = data2.ok ? '已更新' : '失败';
            if (data2.ok) loadUpdates();
          };
          setTimeout(poll, 800);
        });
      });
    } catch (err) { /* ignore */ }
  }

  async function loadSources() {
    const list = document.getElementById('source-list');
    const mirrors = document.getElementById('mirror-list');
    try {
      const data = await fetch('/api/store/sources').then((r) => r.json());
      list.innerHTML = data.sources.length
        ? data.sources.map((url) => `<div class="source-row"><span>${url}</span><button data-ping="${url}">测速</button><em></em></div>`).join('')
        : '<p class="hint">未配置源</p>';
      mirrors.innerHTML = data.mirrors.map((m) => `<div class="source-row"><span>${m.name}</span><small>${m.url}</small><button data-ping="${m.url}">测速</button><em></em></div>`).join('');
      document.querySelectorAll('[data-ping]').forEach((button) => {
        button.addEventListener('click', async () => {
          const target = button.parentElement.querySelector('em');
          target.textContent = '…';
          const res = await fetch('/api/store/ping', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ url: button.dataset.ping }) });
          target.textContent = res.ok ? `${await res.text()} ms` : '不可达';
        });
      });
    } catch (err) {
      list.innerHTML = '<p class="hint">读取失败</p>';
    }
  }

  async function launchDesktopFile(path) {
    await fetch('/api/desktop/launch', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ path }) });
    takeNotification('Finder', '已请求启动应用', path.split('/').pop());
  }

  async function refreshDesktopIcons() {
    try {
      const data = await fetch('/api/desktop/apps').then((r) => r.json());
      const host = document.getElementById('desktop-icons');
      const current = new Set(data.apps.filter((app) => app.shortcut).map((app) => app.name));
      host.querySelectorAll('.dynamic-app').forEach((el) => { if (!current.has(el.querySelector('span')?.textContent)) el.remove(); });
      const known = new Set([...host.querySelectorAll('.desk-icon')].map((el) => el.querySelector('span')?.textContent));
      data.apps.filter((app) => app.shortcut).forEach((app) => {
        if (known.has(app.name)) return;
        known.add(app.name);
        const btn = document.createElement('button');
        btn.className = 'desk-icon dynamic-app';
        btn.title = `双击打开 ${app.name}`;
        btn.dataset.desk = app.path;
        btn.innerHTML = `<img src="${app.icon}" alt="" onerror="${iconFallback}"><span>${escHtml(app.name)}</span>`;
        btn.addEventListener('click', (event) => {
          document.querySelectorAll('.desk-icon').forEach((other) => other.classList.toggle('selected', other === btn));
          if (event.detail === 2) launchDesktopFile(app.path);
        });
        btn.addEventListener('dblclick', (event) => event.preventDefault());
        host.appendChild(btn);
      });
    } catch (err) { /* ignore */ }
  }

  async function runDesktopApp(app) {
    if (app === 'appstore') { openStore(); return; }
    if (app === 'system-preferences') { openSettings(); return; }
    if (app === 'terminal') {
      bounceDock('terminal');
      const term = [...state.windows.values()].find((w) => /Terminal|终端/i.test(w.info.title));
      if (term) { send({ t: 'focus', id: term.info.id }); state.focus = term.info.id; requestDraw(); return; }
    }
    await fetch('/api/launch', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ app }) });
  }

  function setupDesktopIcons() {
    const dock = document.getElementById('dock');
    document.querySelectorAll('.desk-icon').forEach((icon) => {
      icon.setAttribute('draggable', 'true');
      icon.addEventListener('dragstart', (event) => {
        event.dataTransfer.setData('text/pandadesk-app', icon.dataset.open);
        event.dataTransfer.effectAllowed = 'copy';
      });
      icon.addEventListener('click', (event) => {
        document.querySelectorAll('.desk-icon').forEach((other) => other.classList.toggle('selected', other === icon));
        if (event.detail === 2) runDesktopApp(icon.dataset.open);
      });
      icon.addEventListener('dblclick', (event) => event.preventDefault());
    });
    dock.addEventListener('dragover', (event) => {
      event.preventDefault();
      event.dataTransfer.dropEffect = 'copy';
      dock.classList.add('drop-target');
    });
    dock.addEventListener('dragleave', () => dock.classList.remove('drop-target'));
    dock.addEventListener('drop', (event) => {
      event.preventDefault();
      dock.classList.remove('drop-target');
      const app = event.dataTransfer.getData('text/pandadesk-app');
      if (app) addToDock(app);
    });
  }

  const finderEl = document.getElementById('finder');
  const calcEl = document.getElementById('calculator');
  let calc = { display: '0', acc: null, op: null, fresh: true, sci: false, expr: '0' };

  function openFinder() {
    revealWindow(finderEl);
    finderEl.style.zIndex = ++domZ;
    setMenuBar('访达');
    bounceDock('finder');
    if (!finderEl.dataset.loaded) {
      finderEl.dataset.loaded = '1';
      const root = document.getElementById('finder-root');
      if (root && window.PandaFinder) window.PandaFinder.mount(root);
      if (window.PandaFinder) window.PandaFinder.open('~');
    }
  }

  async function loadFinder(path, label) {
    const grid = document.getElementById('finder-grid');
    grid.innerHTML = '<p class="hint">正在读取…</p>';
    try {
      const data = await fetch(`/api/files?path=${encodeURIComponent(path)}`).then((r) => r.json());
      document.getElementById('finder-title').textContent = label;
      document.getElementById('finder-path').textContent = data.path;
      finderEl.dataset.cwd = data.path;
      document.querySelectorAll('#finder nav button').forEach((b) => b.classList.toggle('active', b.dataset.path === path));
      if (!data.entries.length) { grid.innerHTML = '<p class="hint">空文件夹</p>'; return; }
      grid.innerHTML = data.entries.map((entry) => `
        <div class="file-item ${entry.dir ? 'dir' : ''}" data-name="${entry.name}" data-dir="${entry.dir}">
          <span class="file-icon">${entry.dir ? '▸' : '≡'}</span>
          <span>${entry.name}</span>
          <small>${entry.dir ? '文件夹' : formatSize(entry.size)}</small>
        </div>`).join('');
      const cwd = data.path;
      grid.querySelectorAll('.file-item').forEach((item) => {
        const full = `${cwd.replace(/\/$/, '')}/${item.dataset.name}`;
        item.addEventListener('dblclick', () => {
          const name = item.dataset.name;
          if (item.dataset.dir === 'true') loadFinder(full, name);
          else if (name.endsWith('.desktop')) launchDesktopFile(full);
          else if (/\.(png|jpg|jpeg|gif|webp|svg|bmp|pdf|txt|md|rs|js|css|json|toml)$/i.test(name)) openPreview(full, name);
          else fetch('/api/open', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ path: full }) });
        });
        item.addEventListener('contextmenu', (event) => {
          event.preventDefault();
          showFileMenu(event.clientX, event.clientY, [
            { label: '打开', run: () => {
              if (item.dataset.dir === 'true') loadFinder(full, item.dataset.name);
              else if (/\.(png|jpg|jpeg|gif|webp|svg|bmp|pdf|txt|md|rs|js|css|json|toml)$/i.test(item.dataset.name)) openPreview(full, item.dataset.name);
              else launchDesktopFile(full);
            } },
            { label: '在预览中打开', run: () => openPreview(full, item.dataset.name) },
            { label: '用系统应用打开', run: () => fetch('/api/open', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ path: full }) }) },
            { sep: true },
            { label: '拷贝路径', run: () => { navigator.clipboard?.writeText(full); takeNotification('Finder', '已拷贝路径', full); } },
          ]);
        });
      });
    } catch (err) {
      grid.innerHTML = '<p class="hint">读取失败</p>';
    }
  }

  function showFileMenu(x, y, items) {
    document.querySelectorAll('.file-menu').forEach((el) => el.remove());
    const menu = document.createElement('div');
    menu.className = 'file-menu';
    menu.style.left = `${Math.min(x, innerWidth - 200)}px`;
    menu.style.top = `${Math.min(y, innerHeight - 170)}px`;
    items.forEach((item) => {
      if (item.sep) { menu.appendChild(document.createElement('hr')); return; }
      const btn = document.createElement('button');
      btn.textContent = item.label;
      btn.addEventListener('click', () => { menu.remove(); item.run(); });
      menu.appendChild(btn);
    });
    document.body.appendChild(menu);
    setTimeout(() => document.addEventListener('pointerdown', function off(ev) {
      if (!menu.contains(ev.target)) { menu.remove(); document.removeEventListener('pointerdown', off); }
    }), 0);
  }

  function formatSize(bytes) {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  }

  function openCalculator() {
    revealWindow(calcEl);
    calcEl.style.zIndex = ++domZ;
    setMenuBar('计算器', ['文件', '编辑', '显示', '窗口', '帮助']);
  }

  function calcRender() {
    document.getElementById('calc-display').textContent = calc.sci ? calc.expr : calc.display;
  }

  function factorial(n) {
    if (n < 0 || n > 170 || !Number.isFinite(n)) return NaN;
    let out = 1;
    for (let i = 2; i <= Math.floor(n); i += 1) out *= i;
    return out;
  }

  function calcEval(expr) {
    let work = String(expr)
      .replace(/π/g, '(3.141592653589793)')
      .replace(/√/g, 'Math.sqrt')
      .replace(/sin\(/g, 'Math.sin(')
      .replace(/cos\(/g, 'Math.cos(')
      .replace(/tan\(/g, 'Math.tan(')
      .replace(/ln\(/g, 'Math.log(')
      .replace(/log\(/g, 'Math.log10(')
      .replace(/\^/g, '**')
      .replace(/\be\b/g, '(2.718281828459045)');
    while (/(\d+(?:\.\d+)?)!/.test(work)) {
      work = work.replace(/(\d+(?:\.\d+)?)!/g, (_, num) => String(factorial(parseFloat(num))));
    }
    if (/[^0-9+\-*/().,%\s]/.test(work)) return NaN;
    try {
      const value = Function(`return (${work})`)();
      return typeof value === 'number' ? value : NaN;
    } catch (err) { return NaN; }
  }

  function calcCompute() {
    const value = parseFloat(calc.display);
    if (calc.acc === null || calc.op === null) return value;
    switch (calc.op) {
      case '+': return calc.acc + value;
      case '-': return calc.acc - value;
      case '*': return calc.acc * value;
      case '/': return calc.op && value === 0 ? calc.acc : calc.acc / value;
      default: return value;
    }
  }

  function calcKey(key) {
    if (calc.sci && key !== 'clear') {
      if (key === '=') {
        const value = calcEval(calc.expr);
        calc.expr = Number.isFinite(value) ? String(Number(value.toPrecision(12))) : '错误';
        calcRender(); return;
      }
      if (key === 'sign') { calc.expr = `-(${calc.expr})`; calcRender(); return; }
      if (key === '%') { calc.expr = `(${calc.expr})/100`; calcRender(); return; }
      if (key === 'del') { calc.expr = calc.expr.length > 1 ? calc.expr.slice(0, -1) : '0'; calcRender(); return; }
      if (calc.expr === '0' && '0123456789πe('.includes(key)) calc.expr = key;
      else calc.expr += key;
      calcRender(); return;
    }
    if (key === 'clear') { calc = { ...calc, display: '0', acc: null, op: null, fresh: true, expr: '0' }; calcRender(); return; }
    if (key === 'sign') { calc.display = String(-parseFloat(calc.display)); calcRender(); return; }
    if (key === 'percent') { calc.display = String(parseFloat(calc.display) / 100); calcRender(); return; }
    if ('0123456789.'.includes(key)) {
      if (calc.fresh) { calc.display = key === '.' ? '0.' : key; calc.fresh = false; }
      else if (!(key === '.' && calc.display.includes('.'))) calc.display += key;
      calcRender(); return;
    }
    if (key === '=') {
      calc.display = String(calcCompute());
      calc.acc = null; calc.op = null; calc.fresh = true; calcRender(); return;
    }
    const value = parseFloat(calc.display);
    calc.acc = calc.op === null ? value : calcCompute();
    calc.op = key;
    calc.display = String(calc.acc);
    calc.fresh = true;
    calcRender();
  }

  function setupFinderAndCalculator() {
    document.querySelectorAll('.calc-keys button').forEach((button) => {
      button.addEventListener('click', () => calcKey(button.dataset.key));
    });
    document.getElementById('calc-sci').addEventListener('click', () => {
      calc.sci = !calc.sci;
      document.getElementById('calc-sci-panel').hidden = !calc.sci;
      document.querySelector('.calc-body').classList.toggle('sci', calc.sci);
      document.getElementById('calc-sci').textContent = calc.sci ? '基本' : '科学';
      if (calc.sci) calc.expr = calc.display === '0' ? '0' : calc.display;
      calcRender();
    });
    document.querySelectorAll('#calc-sci-panel button').forEach((btn) => {
      btn.addEventListener('click', () => calcKey(btn.dataset.sci));
    });
    calcRender();
  }


  /* ---------------- 备忘录 / 提醒事项 / 预览 ---------------- */
  const NOTES_KEY = 'pandadesk-notes';
  const REM_KEY = 'pandadesk-reminders';
  let noteState = { list: [], active: null };

  function loadNotes() {
    try { noteState.list = JSON.parse(localStorage.getItem(NOTES_KEY) || '[]'); } catch (err) { noteState.list = []; }
    if (!noteState.list.length) {
      noteState.list = [
        { id: 'n1', title: 'PandaDesk 待办', text: '1. App Store 接真实数据源\n2. 系统设置补齐面板\n3. 截图验收', updated: Date.now() },
        { id: 'n2', title: '关于这台机器', text: 'Ubuntu 22.04 · Xvfb 1920×1080\n所有窗口都是 DOM 壳 + X11 像素流。', updated: Date.now() - 86400000 },
      ];
      saveNotes();
    }
    if (!noteState.active || !noteState.list.some((n) => n.id === noteState.active)) noteState.active = noteState.list[0].id;
  }

  function saveNotes() {
    try { localStorage.setItem(NOTES_KEY, JSON.stringify(noteState.list)); } catch (err) { /* ignore */ }
  }

  function renderNotes() {
    const list = document.getElementById('notes-list');
    list.innerHTML = noteState.list.map((n) => `
      <button class="note-item ${n.id === noteState.active ? 'active' : ''}" data-id="${n.id}">
        <b>${escHtml(n.title || '新备忘录')}</b>
        <small>${new Date(n.updated).toLocaleDateString('zh-CN')} · ${escHtml((n.text || '').slice(0, 34))}</small>
      </button>`).join('');
    list.querySelectorAll('.note-item').forEach((item) => {
      item.addEventListener('click', () => { noteState.active = item.dataset.id; renderNotes(); renderNoteEditor(); });
    });
    renderNoteEditor();
  }

  function renderNoteEditor() {
    const note = noteState.list.find((n) => n.id === noteState.active);
    if (!note) return;
    document.getElementById('note-title').value = note.title;
    document.getElementById('note-text').value = note.text;
    document.getElementById('note-meta').textContent = `最后编辑 ${new Date(note.updated).toLocaleString('zh-CN')}`;
  }

  function openNotes() {
    revealWindow(document.getElementById('notes'));
    setMenuBar('备忘录', ['文件', '编辑', '格式', '显示', '窗口', '帮助']);
    document.getElementById('notes').style.zIndex = ++domZ;
    loadNotes();
    renderNotes();
    bounceDock('notes');
  }

  function setupNotes() {
    document.getElementById('note-add').addEventListener('click', () => {
      const id = `n${Date.now()}`;
      noteState.list.unshift({ id, title: '新备忘录', text: '', updated: Date.now() });
      noteState.active = id;
      saveNotes(); renderNotes();
      document.getElementById('note-title').focus();
    });
    const bind = (el, key) => {
      el.addEventListener('input', () => {
        const note = noteState.list.find((n) => n.id === noteState.active);
        if (!note) return;
        note[key] = el.value;
        note.updated = Date.now();
        saveNotes();
        if (key === 'title') renderNotes();
        document.getElementById('note-meta').textContent = `最后编辑 ${new Date(note.updated).toLocaleString('zh-CN')}`;
      });
    };
    bind(document.getElementById('note-title'), 'title');
    bind(document.getElementById('note-text'), 'text');
  }

  let remState = [];

  function loadRems() {
    try { remState = JSON.parse(localStorage.getItem(REM_KEY) || '[]'); } catch (err) { remState = []; }
    if (!remState.length) {
      remState = [
        { id: 'r1', text: '验收 App Store 安装进度', done: false },
        { id: 'r2', text: '给设置面板补截图', done: false },
        { id: 'r3', text: '跑一遍 ⌘Space 搜索', done: true },
      ];
      saveRems();
    }
  }

  function saveRems() {
    try { localStorage.setItem(REM_KEY, JSON.stringify(remState)); } catch (err) { /* ignore */ }
  }

  function renderRems() {
    const list = document.getElementById('rem-list');
    list.innerHTML = remState.map((r) => `
      <div class="rem-item ${r.done ? 'done' : ''}" data-id="${r.id}">
        <input type="checkbox" ${r.done ? 'checked' : ''}>
        <span>${escHtml(r.text)}</span>
        <button title="删除">×</button>
      </div>`).join('');
    document.getElementById('rem-count').textContent = `${remState.filter((r) => !r.done).length} 项待完成`;
    list.querySelectorAll('.rem-item').forEach((row) => {
      row.querySelector('input').addEventListener('change', () => {
        const rem = remState.find((r) => r.id === row.dataset.id);
        rem.done = !rem.done; saveRems(); renderRems();
      });
      row.querySelector('button').addEventListener('click', () => {
        remState = remState.filter((r) => r.id !== row.dataset.id); saveRems(); renderRems();
      });
    });
  }

  function openRems() {
    revealWindow(document.getElementById('reminders'));
    setMenuBar('提醒事项', ['文件', '编辑', '显示', '窗口', '帮助']);
    document.getElementById('reminders').style.zIndex = ++domZ;
    loadRems(); renderRems();
    bounceDock('reminders');
  }

  function setupRems() {
    const add = () => {
      const input = document.getElementById('rem-input');
      const text = input.value.trim();
      if (!text) return;
      remState.unshift({ id: `r${Date.now()}`, text, done: false });
      input.value = ''; saveRems(); renderRems();
    };
    document.getElementById('rem-add-btn').addEventListener('click', add);
    document.getElementById('rem-input').addEventListener('keydown', (event) => { if (event.key === 'Enter') add(); });
  }

  let previewPath = null;
  function openPreview(path, name) {
    const win = document.getElementById('preview');
    revealWindow(win); win.style.zIndex = ++domZ;
    previewPath = path;
    document.getElementById('preview-title').textContent = name || '预览';
    const img = document.getElementById('preview-img');
    const hint = document.getElementById('preview-hint');
    if (/\.(png|jpg|jpeg|gif|webp|svg|bmp)$/i.test(path)) {
      img.hidden = false; hint.hidden = true;
      img.src = `/api/file?path=${encodeURIComponent(path)}`;
      img.style.transform = '';
      img.onload = () => document.getElementById('preview-meta').textContent = `${img.naturalWidth} × ${img.naturalHeight} · ${formatSize(img.naturalWidth * 4)}`;
      img.onerror = () => { img.hidden = true; hint.hidden = false; hint.textContent = '无法预览该文件'; };
    } else if (/\.pdf$/i.test(path)) {
      img.hidden = true; hint.hidden = false;
      hint.innerHTML = `PDF 文件：${escHtml(name || path.split('/').pop())}<br><br><a style="color:#7cb7ff" href="/api/file?path=${encodeURIComponent(path)}" target="_blank">在新标签打开</a>`;
    } else {
      img.hidden = true; hint.hidden = false;
      fetch(`/api/file?path=${encodeURIComponent(path)}`).then((r) => r.text()).then((text) => {
        hint.innerHTML = `<pre style="text-align:left;max-width:90%;max-height:80%;overflow:auto;color:#dfe3e8;font:12px/1.6 monospace">${escHtml(text.slice(0, 8000))}</pre>`;
      });
    }
  }

  function setupPreview() {
    document.getElementById('preview-zoom').addEventListener('click', () => {
      const img = document.getElementById('preview-img');
      const zoomed = img.style.transform === 'scale(1.6)';
      img.style.transform = zoomed ? '' : 'scale(1.6)';
      document.getElementById('preview-zoom').textContent = zoomed ? '适应窗口' : '100%';
    });
  }

  /* ---------------- 启动台 / 任务控制 / Spotlight ---------------- */
  const EXTRA_APPS = [
    { id: 'notes', name: '备忘录', glyph: 'notes' },
    { id: 'reminders', name: '提醒事项', glyph: 'reminders' },
    { id: 'preview', name: '预览', glyph: 'preview' },
    { id: 'calc', name: '计算器', glyph: 'calc' },
    { id: 'settings', name: '系统设置', glyph: 'settings' },
    { id: 'safari', name: 'Safari', glyph: 'safari' },
    { id: 'terminal', name: '终端', glyph: 'terminal' },
    { id: 'appstore', name: 'App Store', glyph: 'appstore' },
    { id: 'finder', name: '访达', glyph: 'finder' },
    { id: 'store', name: 'App Store', glyph: 'appstore' },
    { id: 'control', name: '控制中心', glyph: 'control' },
    { id: 'notify', name: '通知中心', glyph: 'notify' },
  ];

  function glyphSvg(kind) {
    const map = {
      notes: '<svg viewBox="0 0 48 48"><rect x="8" y="5" width="32" height="38" rx="5" fill="#ffd24d"/><rect x="8" y="5" width="32" height="10" rx="5" fill="#ffc21f"/><g stroke="#8a6d1c" stroke-width="1.6"><path d="M14 20h20M14 26h20M14 32h12"/></g></svg>',
      reminders: '<svg viewBox="0 0 48 48"><rect x="7" y="7" width="34" height="34" rx="6" fill="#fff"/><g stroke="#c9ced6"><path d="M14 18h20M14 25h20M14 32h14"/></g><circle cx="10" cy="18" r="2.2" fill="#ff3b30"/><circle cx="10" cy="25" r="2.2" fill="#ff9f0a"/><circle cx="10" cy="32" r="2.2" fill="#34c759"/></svg>',
      preview: '<svg viewBox="0 0 48 48"><rect x="7" y="10" width="34" height="28" rx="5" fill="#fff"/><path d="M7 33l10-9 7 6 8-7 9 10v5H7z" fill="#7fb7ff"/><circle cx="17" cy="19" r="3" fill="#ffd24d"/></svg>',
      calc: '<svg viewBox="0 0 48 48"><rect x="9" y="6" width="30" height="36" rx="5" fill="#d9dde3"/><rect x="13" y="10" width="22" height="8" rx="2" fill="#2b2f36"/><g fill="#7d838a"><rect x="13" y="22" width="5" height="5" rx="1"/><rect x="21" y="22" width="5" height="5" rx="1"/><rect x="29" y="22" width="5" height="5" rx="1"/><rect x="13" y="30" width="5" height="5" rx="1"/><rect x="21" y="30" width="5" height="5" rx="1"/><rect x="29" y="30" width="5" height="5" rx="1"/></g></svg>',
      settings: '<img src="/icons/system-preferences" alt="">',
      safari: '<img src="/icons/safari" alt="">',
      terminal: '<img src="/icons/terminal" alt="">',
      appstore: '<img src="/icons/appstore" alt="">',
      finder: '<img src="/icons/finder" alt="">',
      control: '<svg viewBox="0 0 48 48"><rect x="7" y="8" width="34" height="32" rx="9" fill="#e9ebef"/><circle cx="17" cy="19" r="5" fill="#0a84ff"/><circle cx="31" cy="29" r="5" fill="#ff9f0a"/></svg>',
      notify: '<svg viewBox="0 0 48 48"><path d="M24 8a10 10 0 0 0-10 10v8l-3 6h26l-3-6v-8a10 10 0 0 0-10-10Z" fill="#fff"/><path d="M20 34a4 4 0 0 0 8 0" fill="#fff"/></svg>',
    };
    return map[kind] || '';
  }

  function appIconMarkup(kind) {
    const svg = glyphSvg(kind);
    return svg.startsWith('<img') ? svg : `<span class="lp-glyph" style="background:#fff">${svg}</span>`;
  }

  function openExtra(id) {
    if (id === 'notes') openNotes();
    else if (id === 'reminders') openRems();
    else if (id === 'preview') { const win = document.getElementById('preview'); revealWindow(win); win.style.zIndex = ++domZ; }
    else if (id === 'calc') openCalculator();
    else if (id === 'settings') openSettings();
    else if (id === 'safari') openSafari();
    else if (id === 'terminal') runDesktopApp('terminal');
    else if (id === 'appstore' || id === 'store') openStore();
    else if (id === 'finder') openFinder();
  }

  function openLaunchpad() {
    const pad = document.getElementById('launchpad');
    pad.hidden = false;
    document.getElementById('control-center').hidden = true;
    document.getElementById('notify-center').hidden = true;
    document.getElementById('lp-search').value = '';
    const grid = document.getElementById('lp-grid');
    const apps = [
      { id: 'finder', name: '访达', glyph: 'finder' },
      { id: 'safari', name: 'Safari', glyph: 'safari' },
      { id: 'notes', name: '备忘录', glyph: 'notes' },
      { id: 'reminders', name: '提醒事项', glyph: 'reminders' },
      { id: 'preview', name: '预览', glyph: 'preview' },
      { id: 'calc', name: '计算器', glyph: 'calc' },
      { id: 'terminal', name: '终端', glyph: 'terminal' },
      { id: 'appstore', name: 'App Store', glyph: 'appstore' },
      { id: 'settings', name: '系统设置', glyph: 'settings' },
    ];
    grid.innerHTML = apps.map((app) => `<button class="lp-app" data-extra="${app.id}">${appIconMarkup(app.glyph)}<span>${app.name}</span></button>`).join('');
    grid.querySelectorAll('.lp-app').forEach((btn) => {
      btn.addEventListener('click', () => { pad.hidden = true; openExtra(btn.dataset.extra); });
    });
    document.getElementById('lp-search').focus();
  }

  function setupLaunchpad() {
    document.getElementById('launchpad').addEventListener('click', (event) => {
      if (event.target.id === 'launchpad') event.currentTarget.hidden = true;
    });
    document.getElementById('lp-search').addEventListener('input', (event) => {
      const term = event.target.value.trim().toLowerCase();
      document.querySelectorAll('.lp-app').forEach((btn) => {
        btn.hidden = term.length > 0 && !btn.textContent.toLowerCase().includes(term);
      });
    });
  }

  // 把桌面画布上每个 X11 窗口的真实画面缩进任务控制卡片，替代“服务器画面”占位
  function paintMissionThumbs(grid) {
    const thumbs = [...grid.querySelectorAll('.mc-x11-wrap canvas')];
    if (!thumbs.length) return;
    const paint = () => {
      const v = state.view;
      const rect = canvas.getBoundingClientRect();
      const ratio = rect.width ? canvas.width / rect.width : 1;
      for (const cv of thumbs) {
        const win = state.windows.get(Number(cv.dataset.shot));
        if (!win) continue;
        const i = win.info;
        const s = Math.min(360 / Math.max(i.w, 1), 170 / Math.max(i.h, 1), 2);
        cv.width = Math.max(1, Math.round(i.w * s));
        cv.height = Math.max(1, Math.round(i.h * s));
        const ctx2d = cv.getContext('2d');
        ctx2d.imageSmoothingEnabled = true;
        ctx2d.imageSmoothingQuality = 'high';
        try {
          ctx2d.drawImage(
            canvas,
            (i.x * v.scale + v.ox) * ratio,
            (i.y * v.scale + v.oy) * ratio,
            Math.max(1, i.w * v.scale * ratio),
            Math.max(1, i.h * v.scale * ratio),
            0, 0, cv.width, cv.height,
          );
        } catch (err) { /* 画布尚未就绪就留空 */ }
      }
    };
    requestDraw();
    requestAnimationFrame(paint);
    setTimeout(paint, 260);
  }

  function openMission() {
    const mission = document.getElementById('mission');
    mission.hidden = false;
    document.getElementById('control-center').hidden = true;
    document.getElementById('notify-center').hidden = true;
    document.getElementById('launchpad').hidden = true;
    const grid = document.getElementById('mission-grid');
    const cards = [];
    document.querySelectorAll('.desk-window:not([hidden]):not(.space-hidden)').forEach((win) => {
      const title = win.querySelector('.win-title')?.textContent.trim() || win.id;
      const box = win.getBoundingClientRect();
      const scale = Math.min(360 / Math.max(box.width, 1), 210 / Math.max(box.height, 1), 0.6);
      cards.push(`<button class="mission-card" data-dom="${win.id}"><div class="mc-bar"><span class="lights" style="position:static"><i class="light red" style="width:8px;height:8px"></i><i class="light yellow" style="width:8px;height:8px"></i><i class="light green" style="width:8px;height:8px"></i></span><span>${escHtml(title)}</span></div><div class="mc-shot" data-win="${win.id}" data-scale="${scale}"></div></button>`);
    });
    for (const win of state.windows.values()) {
      cards.push(`<button class="mission-card" data-x11="${win.info.id}"><div class="mc-bar"><span>X11</span><span>${escHtml(win.info.title || '窗口')}</span></div><div class="mc-shot mc-x11-wrap"><canvas data-shot="${win.info.id}"></canvas></div></button>`);
    }
    grid.innerHTML = cards.join('') || '<p class="hint" style="color:#fff">没有打开的窗口</p>';
    paintMissionThumbs(grid);
    const spaces = document.getElementById('mission-spaces');
    spaces.innerHTML = [1, 2, 3].map((n) => `<button class="space-chip${n === activeSpace ? ' active' : ''}" data-space="${n}"><span>桌面 ${n}</span><small>${document.querySelectorAll(`.desk-window[data-space="${n}"]`).length} 个窗口</small></button>`).join('');
    spaces.querySelectorAll('[data-space]').forEach((btn) => {
      btn.addEventListener('click', () => { switchSpace(Number(btn.dataset.space)); mission.hidden = true; });
    });
    grid.querySelectorAll('.mc-shot[data-win]').forEach((shot) => {
      const src = document.getElementById(shot.dataset.win);
      if (!src) return;
      const box = src.getBoundingClientRect();
      const clone = src.cloneNode(true);
      clone.removeAttribute('id');
      clone.querySelectorAll('[id]').forEach((el) => el.removeAttribute('id'));
      clone.style.cssText = `position:absolute;left:0;top:0;width:${box.width}px;height:${box.height}px;transform:translateX(-50%) scale(${shot.dataset.scale});transform-origin:top center;pointer-events:none;box-shadow:none;border-radius:8px;`;
      shot.appendChild(clone);
    });
    grid.querySelectorAll('[data-dom]').forEach((card) => {
      card.addEventListener('click', () => {
        const win = document.getElementById(card.dataset.dom);
        if (typeof restoreDeskWindow === 'function') restoreDeskWindow(win);
        else { win.hidden = false; win.style.zIndex = ++domZ; }
        mission.hidden = true;
      });
    });
    grid.querySelectorAll('[data-x11]').forEach((card) => {
      card.addEventListener('click', () => {
        send({ t: 'focus', id: Number(card.dataset.x11) });
        state.focus = Number(card.dataset.x11);
        requestDraw();
        mission.hidden = true;
      });
    });
  }

  function setupMission() {
    document.getElementById('mission').addEventListener('click', (event) => {
      if (event.target.id === 'mission') event.currentTarget.hidden = true;
    });
  }

  const SPOT_ITEMS = () => {
    const items = [
      { name: '备忘录', sub: '应用', kind: 'notes', run: () => openNotes() },
      { name: '提醒事项', sub: '应用', kind: 'reminders', run: () => openRems() },
      { name: '预览', sub: '应用', kind: 'preview', run: () => openExtra('preview') },
      { name: '计算器', sub: '应用', kind: 'calc', run: () => openCalculator() },
      { name: '系统设置', sub: '应用', kind: 'settings', run: () => openSettings() },
      { name: '外观设置', sub: '系统设置', kind: 'settings', run: () => { openSettings(); showPane('appearance'); } },
      { name: '桌面与程序坞', sub: '系统设置', kind: 'settings', run: () => { openSettings(); showPane('desktop'); } },
      { name: '显示器', sub: '系统设置', kind: 'settings', run: () => { openSettings(); showPane('displays'); } },
      { name: '声音', sub: '系统设置', kind: 'settings', run: () => { openSettings(); showPane('sound'); } },
      { name: '网络', sub: '系统设置', kind: 'settings', run: () => { openSettings(); showPane('network'); } },
      { name: '键盘', sub: '系统设置', kind: 'settings', run: () => { openSettings(); showPane('keyboard'); } },
      { name: '时间与地区', sub: '系统设置', kind: 'settings', run: () => { openSettings(); showPane('time'); } },
      { name: 'App Store', sub: '应用', kind: 'appstore', run: () => openStore() },
      { name: 'Safari', sub: '应用', kind: 'safari', run: () => openSafari() },
      { name: '访达', sub: '应用', kind: 'finder', run: () => openFinder() },
      { name: '任务控制', sub: '系统', kind: 'control', run: () => openMission() },
      { name: '控制中心', sub: '系统', kind: 'control', run: () => toggleControlCenter() },
      { name: '通知中心', sub: '系统', kind: 'notify', run: () => toggleNotifyCenter() },
    ];
    return items;
  };

  let spotIndex = 0;
  function updateSpotlight(term) {
    const items = SPOT_ITEMS().filter((i) => !term || (i.name + i.sub).toLowerCase().includes(term.toLowerCase())).slice(0, 12);
    spotIndex = 0;
    const list = document.getElementById('spot-results');
    list.innerHTML = items.map((item, i) => `<button class="spot-row ${i === 0 ? 'active' : ''}" data-i="${i}">${appIconMarkup(item.kind)}<b>${escHtml(item.name)}</b><small>${escHtml(item.sub)}</small></button>`).join('');
    list._items = items;
    list.querySelectorAll('.spot-row').forEach((row) => {
      row.addEventListener('click', () => { const item = list._items[Number(row.dataset.i)]; item.run(); hideSpotlight(); });
    });
  }

  function openSpotlight() {
    document.getElementById('spotlight').hidden = false;
    document.getElementById('control-center').hidden = true;
    document.getElementById('notify-center').hidden = true;
    const input = document.getElementById('spot-input');
    input.value = '';
    updateSpotlight('');
    input.focus();
  }

  function hideSpotlight() { document.getElementById('spotlight').hidden = true; }

  function setupSpotlight() {
    document.getElementById('spotlight').addEventListener('click', (event) => { if (event.target.id === 'spotlight') hideSpotlight(); });
    const input = document.getElementById('spot-input');
    input.addEventListener('input', () => updateSpotlight(input.value.trim()));
    input.addEventListener('keydown', (event) => {
      const list = document.getElementById('spot-results');
      const items = list._items || [];
      if (event.key === 'Enter' && items[spotIndex]) { items[spotIndex].run(); hideSpotlight(); }
      if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
        event.preventDefault();
        spotIndex = Math.max(0, Math.min(items.length - 1, spotIndex + (event.key === 'ArrowDown' ? 1 : -1)));
        list.querySelectorAll('.spot-row').forEach((row, i) => row.classList.toggle('active', i === spotIndex));
      }
      if (event.key === 'Escape') hideSpotlight();
    });
  }

  /* ---------------- 控制中心 / 通知中心 ---------------- */
  let notifications = [];

  function loadNotifications() {
    try { notifications = JSON.parse(localStorage.getItem('pandadesk-notifications') || '[]'); } catch (err) { notifications = []; }
  }

  function saveNotifications() {
    try { localStorage.setItem('pandadesk-notifications', JSON.stringify(notifications.slice(0, 20))); } catch (err) { /* ignore */ }
  }

  function takeNotification(app, title, body) {
    notifications.unshift({ id: Date.now(), app, title, body, time: new Date().toISOString() });
    saveNotifications();
    renderNotifications();
  }

  function renderNotifications() {
    const list = document.getElementById('nc-list');
    if (!list) return;
    list.innerHTML = notifications.length ? notifications.map((n) => `
      <div class="nc-card"><small>${escHtml(n.app)} · ${new Date(n.time).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' })}</small><b>${escHtml(n.title)}</b><p>${escHtml(n.body)}</p></div>`).join('')
      : '<p class="hint">没有新通知</p>';
    const date = document.getElementById('nc-date');
    if (date) date.textContent = new Date().toLocaleDateString('zh-CN', { month: 'long', day: 'numeric', weekday: 'long' });
  }

  function toggleNotifyCenter() {
    const panel = document.getElementById('notify-center');
    panel.hidden = !panel.hidden;
    if (!panel.hidden) { renderNotifications(); document.getElementById('control-center').hidden = true; }
  }

  function toggleControlCenter() {
    const panel = document.getElementById('control-center');
    panel.hidden = !panel.hidden;
    if (!panel.hidden) { syncControlCenter(); document.getElementById('notify-center').hidden = true; }
  }

  function syncControlCenter() {
    const dark = document.body.dataset.theme === 'dark';
    document.querySelector('[data-cc="dark"]')?.classList.toggle('on', dark);
    const wifi = document.getElementById('wifi-toggle')?.checked;
    document.querySelector('[data-cc="wifi"]')?.classList.toggle('on', wifi !== false);
  }

  function setupControlCenter() {
    document.getElementById('cc-btn')?.addEventListener('click', (event) => { event.stopPropagation(); toggleControlCenter(); });
    document.getElementById('spot-btn')?.addEventListener('click', (event) => { event.stopPropagation(); openSpotlight(); });
    document.getElementById('clock')?.addEventListener('click', (event) => { event.stopPropagation(); toggleNotifyCenter(); });
    document.querySelectorAll('.cc-toggle').forEach((btn) => {
      btn.addEventListener('click', () => {
        const key = btn.dataset.cc;
        if (key === 'dark') {
          const dark = document.body.dataset.theme !== 'dark';
          applyTheme(dark ? 'dark' : 'light');
        } else if (key === 'wifi') {
          const input = document.getElementById('wifi-toggle');
          input.checked = !input.checked;
          input.dispatchEvent(new Event('change'));
        } else {
          btn.classList.toggle('on');
          const small = btn.querySelector('small');
          if (small) small.textContent = btn.classList.contains('on') ? '已打开' : '关闭';
        }
      });
    });
    document.getElementById('cc-brightness').addEventListener('input', (event) => {
      const b = document.getElementById('brightness');
      b.value = event.target.value;
      b.dispatchEvent(new Event('input'));
    });
    document.getElementById('cc-volume').addEventListener('input', (event) => {
      const v = document.getElementById('volume');
      v.value = event.target.value;
      v.dispatchEvent(new Event('input'));
    });
    document.getElementById('nc-clear').addEventListener('click', () => { notifications = []; saveNotifications(); renderNotifications(); });
  }

  /* ---------------- Safari ---------------- */
  const SAFARI_KEY = 'pandadesk-safari-v2';
  const SAFARI_PRIVATE_KEY = 'pandadesk-safari-private';
  const FAVS_KEY = 'pandadesk-safari-favs';
  const START_URL = 'pandadesk://start';
  const SAFARI_MENUS = ['文件', '编辑', '显示', '历史', '书签', '窗口', '帮助'];
  const DEFAULT_FAVS = [
    { url: 'https://github.com', title: 'GitHub' },
    { url: 'https://www.apple.com', title: 'Apple' },
    { url: 'https://developer.mozilla.org', title: 'MDN' },
    { url: 'https://www.microsoft.com', title: 'Microsoft' },
  ];

  const SA_ICON = {
    back: '<svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true"><path d="M10.4 2.6 5.2 8l5.2 5.4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    forward: '<svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true"><path d="M5.6 2.6 10.8 8l-5.2 5.4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    reload: '<svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true"><path d="M13.1 8.2a5.1 5.1 0 1 1-1.9-4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/><path d="M13.3 2.4v2.9h-2.9" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    share: '<svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M8 1.9v8M8 1.9 5.4 4.5M8 1.9l2.6 2.6M3.3 6.4v7.2h9.4V6.4" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    lock: '<svg viewBox="0 0 12 14" width="10" height="11" aria-hidden="true"><rect x="1.7" y="6.1" width="8.6" height="6.4" rx="1.7" fill="currentColor" opacity=".9"/><path d="M3.5 6.1V4.3a2.5 2.5 0 0 1 5 0v1.8" fill="none" stroke="currentColor" stroke-width="1.2"/></svg>',
    mask: '<svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path d="M1.9 8.4c0-1.9 1.4-3.3 3-3.3 1 0 1.8.5 3.1.5s2.1-.5 3.1-.5c1.6 0 3 1.4 3 3.3 0 1.9-1.6 3-3.7 3-1 0-1.4-.4-2.4-.4s-1.4.4-2.4.4c-2.1 0-3.7-1.1-3.7-3Z" fill="none" stroke="currentColor" stroke-width="1.15"/><circle cx="5" cy="8.2" r=".95" fill="currentColor"/><circle cx="11" cy="8.2" r=".95" fill="currentColor"/></svg>',
    close: '<svg viewBox="0 0 10 10" width="9" height="9" aria-hidden="true"><path d="M2.2 2.2 7.8 7.8M7.8 2.2 2.2 7.8" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>',
    server: '<svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true"><rect x="2.2" y="3.1" width="11.6" height="8.3" rx="1.4" fill="none" stroke="currentColor" stroke-width="1.35"/><path d="M4.4 13.4h7.2" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/></svg>',
    plus: '<svg viewBox="0 0 12 12" width="11" height="11" aria-hidden="true"><path d="M6 1.7v8.6M1.7 6h8.6" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/></svg>',
  };

  const safariWindows = [];
  let safariSeq = 0;
  let safariNav = 0;
  let safariFront = null;
  let activeApp = '访达';
  const escHtml = (v) => String(v == null ? '' : v).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

  function setMenuBar(app, menus) {
    activeApp = app;
    const list = menus || ['文件', '编辑', '显示', '前往', '窗口', '帮助'];
    const appId = MENUBAR_ID[app] || 'finder';
    // 菜单栏由外壳统一渲染（带下拉与快捷键）；app.js 只负责告诉它当前应用。
    if (window.PandaUI && typeof window.PandaUI.setApp === 'function') {
      window.PandaUI.setApp(appId, app, { titles: list, x11Id: null });
      return;
    }
    const nameEl = document.querySelector('#menubar .app-name');
    const left = document.querySelector('#menubar .mb-left');
    if (!nameEl || !left) return;
    if (nameEl.textContent !== app) nameEl.textContent = app;
    const current = [...left.querySelectorAll('.menu')].map((el) => el.textContent);
    if (current.join('|') === list.join('|')) return;
    left.querySelectorAll('.menu').forEach((el) => el.remove());
    for (const item of list) {
      const span = document.createElement('span');
      span.className = 'menu';
      span.textContent = item;
      left.appendChild(span);
    }
  }

  const MENUBAR_ID = {
    访达: 'finder',
    系统设置: 'system-preferences',
    'App Store': 'appstore',
    Safari: 'safari',
    终端: 'terminal',
    计算器: 'calculator',
    备忘录: 'notes',
    提醒事项: 'reminders',
    预览: 'preview',
    文本编辑器: 'mousepad',
  };

  // X11 原生窗口按 WM_CLASS 映射菜单栏（Terminal / Mousepad / xclock / xeyes）
  function setMenuForX11(info) {
    const cls = (info.class || info.title || '').toLowerCase();
    let app = 'terminal';
    let name = '终端';
    let menus = ['Shell', '编辑', '显示', '窗口', '帮助'];
    if (cls.includes('code') && !cls.includes('xterm')) {
      app = 'vscode'; name = 'Code';
      menus = ['文件', '编辑', '选择', '查看', '前往', '运行', '终端', '窗口', '帮助'];
    }
    else if (cls.includes('mousepad')) { app = 'mousepad'; name = '文本编辑器'; menus = ['文件', '编辑', '搜索', '查看', '文档', '帮助']; }
    else if (cls.includes('xclock')) { app = 'xclock'; name = '时钟'; menus = ['文件', '编辑', '显示', '窗口', '帮助']; }
    else if (cls.includes('xeyes')) { app = 'xeyes'; name = '眼睛'; menus = ['文件', '编辑', '显示', '窗口', '帮助']; }
    else if (!cls.includes('xterm') && !cls.includes('terminal')) { app = 'terminal'; name = '终端'; menus = ['Shell', '编辑', '显示', '窗口', '帮助']; }
    const nameEl = document.querySelector('#menubar .app-name');
    const left = document.querySelector('#menubar .mb-left');
    if (nameEl) nameEl.textContent = name;
    if (left) {
      left.querySelectorAll('.menu').forEach((el) => el.remove());
      for (const item of menus) {
        const span = document.createElement('span');
        span.className = 'menu';
        span.textContent = item;
        left.appendChild(span);
      }
    }
    activeApp = name;
    window.PandaUI?.setApp?.(app, name, { titles: menus, x11Id: info.id });
  }

  function normalizeUrl(raw) {
    const value = String(raw || '').trim();
    if (!value) return '';
    if (/^pandadesk:\/\//i.test(value)) return START_URL;
    if (/^https?:\/\//i.test(value)) return value;
    if (/^(localhost|127\.0\.0\.1)(:\d+)?(\/|$)/i.test(value)) return `http://${value}`;
    return `https://${value.replace(/^\/+/, '')}`;
  }

  function hostOf(url) {
    try {
      return new URL(url).host.replace(/^www\./, '');
    } catch (err) {
      return String(url || '').replace(/^https?:\/\//, '').split('/')[0];
    }
  }

  function letterFor(value) {
    const text = String(value || 'S').replace(/^www\./, '').trim();
    return (text[0] || 'S').toUpperCase();
  }

  function hueFor(value) {
    let hue = 0;
    for (const ch of String(value || '')) hue = (hue * 31 + ch.charCodeAt(0)) % 360;
    return hue;
  }

  function loadFavs() {
    try {
      const saved = JSON.parse(localStorage.getItem(FAVS_KEY) || 'null');
      if (Array.isArray(saved)) return saved;
    } catch (err) { /* ignore */ }
    return DEFAULT_FAVS.slice();
  }

  function saveFavs(list) {
    try { localStorage.setItem(FAVS_KEY, JSON.stringify(list)); } catch (err) { /* ignore */ }
  }

  function addFav(raw) {
    const url = normalizeUrl(raw);
    if (!url || url === START_URL) return;
    const list = loadFavs();
    if (list.some((item) => item.url === url)) return;
    list.push({ url, title: hostOf(url) });
    saveFavs(list);
  }

  function safariSave() {
    const pub = [];
    const priv = [];
    for (const w of safariWindows) {
      if (!w.el || !w.el.isConnected) continue;
      const record = {
        left: Math.round(parseFloat(w.el.style.left) || w.el.offsetLeft || 0),
        top: Math.round(parseFloat(w.el.style.top) || w.el.offsetTop || 0),
        width: Math.round(parseFloat(w.el.style.width) || w.el.offsetWidth || 0),
        height: Math.round(parseFloat(w.el.style.height) || w.el.offsetHeight || 0),
        min: !!w.el.hidden,
        active: w.active,
        tabs: w.tabs.map((t) => ({ url: t.url, title: t.title, history: t.history, index: t.index })),
      };
      if (w.private) priv.push(record); else pub.push(record);
    }
    try {
      localStorage.setItem(SAFARI_KEY, JSON.stringify({ windows: pub }));
      sessionStorage.setItem(SAFARI_PRIVATE_KEY, JSON.stringify({ windows: priv }));
    } catch (err) { /* ignore */ }
  }

  function safariTab(w, url, title) {
    const start = url || START_URL;
    const label = title || (start === START_URL ? (w.private ? '无痕浏览' : '起始页') : hostOf(start));
    return {
      url: start,
      title: title || '',
      history: [{ url: start, title: label }],
      index: 0,
      frame: null,
      loading: false,
      timer: 0,
    };
  }

  function tabTitle(w, tab) {
    if (!tab) return '起始页';
    if (tab.url === START_URL) return w.private ? '无痕浏览' : '起始页';
    return (tab.title || '').trim() || hostOf(tab.url);
  }

  function createSafariWindow(opts = {}) {
    const w = { private: !!opts.private, tabs: [], active: 0, el: null, progTimer: 0 };
    const el = document.createElement('div');
    el.className = 'desk-window safari-window' + (w.private ? ' private' : '');
    el.dataset.win = String(++safariSeq);
    el.style.width = (opts.width || 1000) + 'px';
    el.style.height = (opts.height || 640) + 'px';
    el.style.left = (opts.left != null ? opts.left : 140 + safariWindows.length * 26) + 'px';
    el.style.top = (opts.top != null ? opts.top : 92 + safariWindows.length * 22) + 'px';
    el.innerHTML = `
      <div class="safari-bar">
        <span class="lights"><i class="light red"></i><i class="light yellow"></i><i class="light green"></i></span>
        <div class="safari-nav">
          <button class="safari-btn back" title="后退">${SA_ICON.back}</button>
          <button class="safari-btn forward" title="前进">${SA_ICON.forward}</button>
        </div>
        <div class="safari-address">
          <span class="addr-lock">${SA_ICON.lock}</span>
          <input class="safari-url" type="text" spellcheck="false" autocomplete="off" autocapitalize="off" placeholder="搜索或输入网站名称">
          <span class="load-line"></span>
        </div>
        <button class="safari-btn reload" title="重新载入">${SA_ICON.reload}</button>
        <button class="safari-btn server" title="服务器视角（页面在服务器端渲染）">${SA_ICON.server}</button>
        <button class="safari-btn share" title="共享">${SA_ICON.share}</button>
      </div>
      <div class="safari-tabbar">
        ${w.private ? `<span class="private-chip">${SA_ICON.mask}<b>无痕浏览</b></span>` : ''}
        <div class="safari-tabs"></div>
        <button class="tab-add" title="新建标签页">${SA_ICON.plus}</button>
      </div>
      <div class="safari-body">
        <div class="safari-start" hidden></div>
      </div>`;
    w.el = el;
    w.barEl = el.querySelector('.safari-bar');
    w.tabBarEl = el.querySelector('.safari-tabbar');
    w.tabsEl = el.querySelector('.safari-tabs');
    w.addBtn = el.querySelector('.tab-add');
    w.addrEl = el.querySelector('.safari-address');
    w.input = el.querySelector('.safari-url');
    w.startEl = el.querySelector('.safari-start');
    w.bodyEl = el.querySelector('.safari-body');
    w.loadEl = el.querySelector('.load-line');
    w.serverBtn = el.querySelector('.safari-btn.server');
    w.lights = el.querySelectorAll('.light');

    document.body.appendChild(el);
    el.addEventListener('pointerdown', () => focusSafari(w), true);
    bindSafariDrag(w);
    bindSafariBars(w);
    window.dispatchEvent(new CustomEvent('pandadesk:safari-window', { detail: { el, owner: w } }));

    w.serverSide = true;
    if (w.serverBtn) w.serverBtn.classList.add('on');
    if (w.serverBtn) w.serverBtn.addEventListener('click', () => {
      w.serverSide = !w.serverSide;
      w.serverBtn.classList.toggle('on', w.serverSide);
      const tab = w.tabs[w.active];
      if (tab && tab.url !== START_URL) navigate(w, tab, tab.url, { push: false });
    });
    w.tabs.push(safariTab(w));
    safariWindows.push(w);
    focusSafari(w);
    renderAll(w);
    if (opts.url && opts.url !== START_URL) navigate(w, w.tabs[0], opts.url, { push: false });
    safariSave();
    return w;
  }

  function focusSafari(w) {
    if (!w || !w.el) return;
    w.el.hidden = false;
    w.el.dataset.minimized = '0';
    w.el.classList.remove('minimized');
    MINIMIZED.delete(w.el);
    w.el.style.zIndex = String(++domZ);
    safariFront = w;
    if (typeof focusDeskWindow === 'function') focusDeskWindow(w.el);
    setMenuBar('Safari', SAFARI_MENUS);
  }

  function bindSafariBars(w) {
    // 交通灯统一交给窗口管理器（initDeskWindow），这里只保留 Safari 自己的工具栏按钮

    w.el.querySelector('.safari-btn.back').addEventListener('click', () => safariBack(w));
    w.el.querySelector('.safari-btn.forward').addEventListener('click', () => safariForward(w));
    w.el.querySelector('.safari-btn.reload').addEventListener('click', () => safariReload(w));
    w.el.querySelector('.safari-btn.share').addEventListener('click', () => {
      const tab = w.tabs[w.active];
      if (!tab) return;
      const url = tab.url === START_URL ? 'https://' : tab.url;
      if (navigator.share) navigator.share({ url }).catch(() => {});
      else if (navigator.clipboard) navigator.clipboard.writeText(url).catch(() => {});
    });

    w.addBtn.addEventListener('click', () => newTab(w));
    w.tabsEl.addEventListener('pointerdown', (event) => {
      const tabEl = event.target.closest('.safari-tab');
      if (!tabEl) return;
      event.stopPropagation();
      if (event.target.closest('.tab-close')) { closeTab(w, Number(tabEl.dataset.i)); return; }
      selectTab(w, Number(tabEl.dataset.i));
    });
    w.tabsEl.addEventListener('auxclick', (event) => {
      if (event.button !== 1) return;
      const tabEl = event.target.closest('.safari-tab');
      if (tabEl) { event.preventDefault(); closeTab(w, Number(tabEl.dataset.i)); }
    });

    w.input.addEventListener('focus', () => {
      const tab = w.tabs[w.active];
      w.addrEl.classList.add('editing');
      w.input.value = tab && tab.url !== START_URL ? tab.url : '';
      w.input.select();
    });
    w.input.addEventListener('blur', () => { w.addrEl.classList.remove('editing'); renderAddress(w); });
    w.input.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') {
        event.preventDefault();
        const value = w.input.value.trim();
        w.input.blur();
        const tab = w.tabs[w.active];
        if (!tab) return;
        if (value) navigate(w, tab, value); else showStart(w, tab);
      } else if (event.key === 'Escape') {
        w.input.blur();
        renderAddress(w);
      }
    });

    w.startEl.addEventListener('click', (event) => {
      const addTile = event.target.closest('[data-add]');
      if (addTile) { w.addingFav = true; renderStart(w); return; }
      const del = event.target.closest('.fav-del');
      if (del) {
        event.preventDefault();
        event.stopPropagation();
        const tile = del.closest('.fav-tile');
        saveFavs(loadFavs().filter((f) => f.url !== tile.dataset.url));
        renderStart(w);
        return;
      }
      const tile = event.target.closest('.fav-tile');
      if (tile && tile.dataset.url) {
        event.preventDefault();
        const tab = w.tabs[w.active];
        if (tab) navigate(w, tab, tile.dataset.url);
      }
    });
    w.startEl.addEventListener('keydown', (event) => {
      const input = event.target;
      if (!input || !input.classList || !input.classList.contains('fav-add-input')) return;
      if (event.key === 'Enter') {
        event.preventDefault();
        const value = input.value.trim();
        if (value) { addFav(value); w.addingFav = false; renderStart(w); }
      } else if (event.key === 'Escape') {
        w.addingFav = false;
        renderStart(w);
      }
    });
  }

  function bindSafariDrag(w) {
    const startDrag = (event) => {
      if (event.button !== 0) return;
      if (event.target.closest('button, input, .light, .safari-tab')) return;
      if (w.el.classList.contains('zoomed')) return;
      const start = { x: event.clientX, y: event.clientY, left: w.el.offsetLeft, top: w.el.offsetTop };
      const move = (ev) => {
        w.el.style.left = Math.max(-60, start.left + ev.clientX - start.x) + 'px';
        w.el.style.top = Math.max(28, start.top + ev.clientY - start.y) + 'px';
      };
      const up = () => {
        window.removeEventListener('pointermove', move);
        window.removeEventListener('pointerup', up);
        safariSave();
      };
      window.addEventListener('pointermove', move);
      window.addEventListener('pointerup', up);
    };
    w.barEl.addEventListener('pointerdown', startDrag);
    w.tabBarEl.addEventListener('pointerdown', (event) => {
      if (event.target.closest('.safari-tabs, .safari-tab, .tab-add, .private-chip')) return;
      startDrag(event);
    });
  }


  let browserWs = null;
  function ensureBrowserWs() {
    if (browserWs) return browserWs;
    const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
    browserWs = new WebSocket(`${proto}//${location.host}/ws/browser`);
    browserWs.addEventListener('message', (event) => {
      let payload = null;
      try { payload = JSON.parse(event.data); } catch (err) { return; }
      if (!payload || !payload.data) return;
      for (const w of safariWindows) {
        if (!w.serverSide || !w.shotEl || w.shotEl.hidden) continue;
        w.shotEl.src = `data:image/jpeg;base64,${payload.data}`;
        const tab = w.tabs[w.active];
        if (tab && tab.loading) { tab.loading = false; finishProgress(w); }
      }
    });
    browserWs.addEventListener('close', () => { browserWs = null; });
    return browserWs;
  }

  function bindBrowserInput(w, img, ws) {
    const send = (value) => { if (ws && ws.readyState === 1) ws.send(JSON.stringify(value)); };
    const point = (event) => {
      const rect = img.getBoundingClientRect();
      const width = img.naturalWidth || 1280;
      const height = img.naturalHeight || 800;
      return {
        x: Math.round((event.clientX - rect.left) / rect.width * width),
        y: Math.round((event.clientY - rect.top) / rect.height * height),
      };
    };
    let down = false;
    img.addEventListener('pointerdown', (event) => {
      down = true; img.setPointerCapture(event.pointerId);
      const p = point(event);
      send({ method: 'Input.dispatchMouseEvent', params: { type: 'mousePressed', ...p, button: 'left', clickCount: 1 } });
    });
    img.addEventListener('pointermove', (event) => {
      if (!down) return;
      const p = point(event);
      send({ method: 'Input.dispatchMouseEvent', params: { type: 'mouseMoved', ...p, button: 'left' } });
    });
    img.addEventListener('pointerup', (event) => {
      down = false;
      const p = point(event);
      send({ method: 'Input.dispatchMouseEvent', params: { type: 'mouseReleased', ...p, button: 'left', clickCount: 1 } });
    });
    img.addEventListener('wheel', (event) => {
      event.preventDefault();
      const p = point(event);
      send({ method: 'Input.dispatchMouseEvent', params: { type: 'mouseWheel', ...p, deltaX: 0, deltaY: Math.round(event.deltaY) } });
    }, { passive: false });
    w.el.addEventListener('keydown', (event) => {
      if (!w.serverSide || safariFront !== w) return;
      if (event.metaKey) return;
      if (event.key === 'Backspace' || event.key.length === 1 || ['Enter', 'Escape', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight'].includes(event.key)) {
        event.preventDefault();
        const params = { type: 'keyDown', key: event.key, code: event.code, windowsVirtualKeyCode: event.keyCode };
        if (event.key.length === 1) params.text = event.key;
        send({ method: 'Input.dispatchKeyEvent', params });
        send({ method: 'Input.dispatchKeyEvent', params: { ...params, type: 'keyUp', text: undefined } });
      }
    });
  }

  function ensureFrame(w, tab) {
    if (tab.frame) return tab.frame;
    const frame = document.createElement('iframe');
    frame.className = 'safari-frame';
    frame.setAttribute('referrerpolicy', 'no-referrer');
    frame.hidden = true;
    frame.addEventListener('load', () => {
      tab.loading = false;
      finishProgress(w);
      try {
        const doc = frame.contentDocument;
        const title = doc && doc.title ? doc.title.trim() : '';
        if (title) {
          tab.title = title;
          if (tab.history[tab.index] && tab.history[tab.index].url === tab.url) tab.history[tab.index].title = title;
        }
      } catch (err) { /* iframe 已跳转到跨域页面 */ }
      renderAll(w);
      safariSave();
    });
    w.bodyEl.appendChild(frame);
    tab.frame = frame;
    return frame;
  }

  function startProgress(w) {
    if (w.progTimer) clearInterval(w.progTimer);
    w.loadEl.style.opacity = '1';
    w.loadEl.style.width = '8%';
    let progress = 0.08;
    w.progTimer = setInterval(() => {
      progress = Math.min(0.88, progress + (0.92 - progress) * 0.11);
      w.loadEl.style.width = `${Math.round(progress * 100)}%`;
    }, 210);
  }

  function finishProgress(w) {
    if (w.progTimer) { clearInterval(w.progTimer); w.progTimer = 0; }
    w.loadEl.style.width = '100%';
    setTimeout(() => {
      w.loadEl.style.opacity = '0';
      setTimeout(() => { w.loadEl.style.width = '0'; }, 260);
    }, 170);
  }

  function navigate(w, tab, rawUrl, opts = {}) {
    const url = normalizeUrl(rawUrl);
    if (!url || !tab) return;
    if (url === START_URL) { showStart(w, tab); return; }
    tab.url = url;
    if (opts.title) tab.title = opts.title;
    else tab.title = hostOf(url);
    if (opts.push !== false) {
      tab.history = tab.history.slice(0, tab.index + 1);
      tab.history.push({ url, title: tab.title });
      tab.index = tab.history.length - 1;
    }
    if (w.serverSide) {
      for (const other of w.tabs) if (other.frame) other.frame.hidden = true;
      const bws = ensureBrowserWs();
      if (!w.shotEl) {
        w.shotEl = document.createElement('img');
        w.shotEl.className = 'safari-shot';
        w.shotEl.alt = '';
        bindBrowserInput(w, w.shotEl, bws);
        w.bodyEl.appendChild(w.shotEl);
      }
      w.shotEl.hidden = false;
      tab.loading = true;
      startProgress(w);
      w.startEl.hidden = true;
      if (bws.readyState === 1) fetch(`/api/browser/navigate?url=${encodeURIComponent(url)}`);
      else bws.addEventListener('open', () => fetch(`/api/browser/navigate?url=${encodeURIComponent(url)}`), { once: true });
      renderAll(w);
      safariSave();
      return;
    }
    if (w.shotEl) w.shotEl.hidden = true;
    const frame = ensureFrame(w, tab);
    frame.hidden = false;
    frame.src = `/api/proxy?url=${encodeURIComponent(url)}&_=${++safariNav}`;
    tab.loading = true;
    startProgress(w);
    w.startEl.hidden = true;
    renderAll(w);
    safariSave();
  }

  function showStart(w, tab) {
    tab.url = START_URL;
    tab.title = w.private ? '无痕浏览' : '起始页';
    if (tab.history[tab.index] && tab.history[tab.index].url !== START_URL) {
      tab.history = tab.history.slice(0, tab.index + 1);
      tab.history.push({ url: START_URL, title: tab.title });
      tab.index = tab.history.length - 1;
    }
    tab.loading = false;
    finishProgress(w);
    renderAll(w);
    safariSave();
  }

  function focusAddress(w) {
    const tab = w.tabs[w.active];
    w.input.value = tab && tab.url !== START_URL ? tab.url : '';
    w.input.focus();
    w.input.select();
    w.addrEl.classList.add('editing');
  }

  function safariReload(w) {
    const tab = w.tabs[w.active];
    if (!tab) return;
    if (tab.url === START_URL) { renderStart(w); return; }
    if (w.serverSide) { navigate(w, tab, tab.url, { push: false }); return; }
    const frame = ensureFrame(w, tab);
    tab.loading = true;
    startProgress(w);
    frame.src = `/api/proxy?url=${encodeURIComponent(tab.url)}&_=${Date.now()}`;
    renderTabs(w);
  }

  function safariBack(w) {
    const tab = w.tabs[w.active];
    if (!tab || tab.index <= 0) return;
    tab.index -= 1;
    const entry = tab.history[tab.index];
    navigate(w, tab, entry.url, { push: false, title: entry.title });
  }

  function safariForward(w) {
    const tab = w.tabs[w.active];
    if (!tab || tab.index >= tab.history.length - 1) return;
    tab.index += 1;
    const entry = tab.history[tab.index];
    navigate(w, tab, entry.url, { push: false, title: entry.title });
  }

  function selectTab(w, index) {
    if (index < 0 || index >= w.tabs.length) return;
    w.active = index;
    const tab = w.tabs[index];
    if (tab.url !== START_URL && !tab.frame) {
      const frame = ensureFrame(w, tab);
      frame.hidden = false;
      frame.src = `/api/proxy?url=${encodeURIComponent(tab.url)}`;
      tab.loading = true;
      startProgress(w);
    }
    renderAll(w);
    safariSave();
  }

  function newTab(w, url) {
    const tab = safariTab(w, url || START_URL, '');
    w.tabs.push(tab);
    w.active = w.tabs.length - 1;
    if (url && url !== START_URL) navigate(w, tab, url);
    else { renderAll(w); w.input.focus(); }
    safariSave();
  }

  function closeTab(w, index) {
    const tab = w.tabs[index];
    if (!tab) return;
    if (tab.frame) tab.frame.remove();
    w.tabs.splice(index, 1);
    if (!w.tabs.length) { closeSafariWindow(w); return; }
    w.active = Math.min(index, w.tabs.length - 1);
    renderAll(w);
    safariSave();
  }

  function closeSafariWindow(w) {
    for (const tab of w.tabs) {
      if (tab.frame) tab.frame.remove();
      if (tab.timer) clearInterval(tab.timer);
    }
    if (w.progTimer) clearInterval(w.progTimer);
    w.el.remove();
    const index = safariWindows.indexOf(w);
    if (index >= 0) safariWindows.splice(index, 1);
    if (safariFront === w) {
      safariFront = safariWindows[safariWindows.length - 1] || null;
      if (!safariFront) setMenuBar('访达');
      else focusSafari(safariFront);
    }
    refreshDockState();
    safariSave();
  }

  function renderAll(w) {
    renderTabs(w);
    renderAddress(w);
    renderNav(w);
    const tab = w.tabs[w.active];
    const isStart = !tab || tab.url === START_URL;
    w.startEl.hidden = !isStart;
    for (const item of w.tabs) if (item.frame) item.frame.hidden = !(item === tab && !isStart);
    if (isStart) renderStart(w);
  }

  function renderTabs(w) {
    const html = w.tabs.map((tab, index) => {
      const title = tabTitle(w, tab);
      const active = index === w.active;
      let fav;
      if (tab.url === START_URL) {
        fav = '<img class="tab-img start" src="/icons/safari" alt="">';
      } else {
        fav = `<span class="tab-letter">${escHtml(letterFor(title))}</span><img class="tab-img" src="/api/favicon?url=${encodeURIComponent(tab.url)}" alt="" onerror="this.style.display='none'">`;
      }
      return `<div class="safari-tab${active ? ' active' : ''}${tab.loading ? ' loading' : ''}" data-i="${index}" title="${escHtml(tab.url === START_URL ? title : tab.url)}">
        <span class="tab-fav">${tab.loading ? '<span class="tab-spin"></span>' : fav}</span>
        <span class="tab-title">${escHtml(title)}</span>
        <button class="tab-close" title="关闭标签页">${SA_ICON.close}</button>
      </div>`;
    }).join('');
    w.tabsEl.innerHTML = html;
    const activeEl = w.tabsEl.querySelector('.safari-tab.active');
    if (activeEl) activeEl.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  }

  function renderAddress(w) {
    const tab = w.tabs[w.active];
    w.addrEl.classList.toggle('editing', document.activeElement === w.input);
    w.addrEl.classList.remove('secure', 'start');
    if (!tab || tab.url === START_URL) {
      w.addrEl.classList.add('start');
      if (document.activeElement !== w.input) w.input.value = '';
      return;
    }
    if (tab.url.startsWith('https://')) w.addrEl.classList.add('secure');
    if (document.activeElement !== w.input) w.input.value = tabTitle(w, tab);
  }

  function renderNav(w) {
    const tab = w.tabs[w.active];
    w.el.querySelector('.safari-btn.back').disabled = !tab || tab.index <= 0;
    w.el.querySelector('.safari-btn.forward').disabled = !tab || tab.index >= tab.history.length - 1;
  }

  function renderStart(w) {
    const favs = loadFavs();
    let html = '';
    if (w.private) {
      html += `<div class="private-hero"><span class="hero-mask">${SA_ICON.mask}</span><h2>无痕浏览</h2>
        <p>Safari 不会记录你访问的网页，也不会保存搜索历史、自动填充信息或 Cookie。关闭此窗口后，本次浏览留下的记录将被清除。</p></div>`;
    }
    html += '<h3>收藏</h3><div class="safari-favorites">';
    for (const fav of favs) {
      const title = fav.title || hostOf(fav.url);
      html += `<div class="fav-tile" data-url="${escHtml(fav.url)}">
        <button class="fav-open" data-url="${escHtml(fav.url)}">
          <span class="fav" style="background:hsl(${hueFor(fav.url)} 34% 52%)">
            <b>${escHtml(letterFor(title))}</b>
            <img src="/api/favicon?url=${encodeURIComponent(fav.url)}" alt="" onerror="this.style.display='none'">
          </span>
          <small>${escHtml(title)}</small>
        </button>
        <button class="fav-del" title="移除收藏">${SA_ICON.close}</button>
      </div>`;
    }
    if (w.addingFav) {
      html += `<div class="fav-tile fav-add-tile"><div class="fav-add"><input class="fav-add-input" placeholder="输入网址"><span>回车添加</span></div><small>添加收藏</small></div>`;
    } else {
      html += `<div class="fav-tile fav-add-tile"><button class="fav-open" data-add="1"><span class="fav fav-add-icon">${SA_ICON.plus}</span><small>添加收藏</small></button></div>`;
    }
    html += '</div>';
    if (!w.private) html += '<h3>阅读列表</h3><p class="start-hint">在地址栏输入网址，或点按收藏打开页面。</p>';
    w.startEl.innerHTML = html;
    if (w.addingFav) {
      const input = w.startEl.querySelector('.fav-add-input');
      if (input) setTimeout(() => input.focus(), 0);
    }
  }

  function onProxyMessage(event) {
    const data = event.data;
    if (!data || data.pandadesk !== 1) return;
    for (const w of safariWindows) {
      for (const tab of w.tabs) {
        if (tab.frame && tab.frame.contentWindow === event.source) {
          if (data.kind === 'title' && data.title) {
            tab.title = String(data.title).trim();
            if (tab.history[tab.index] && tab.history[tab.index].url === tab.url) tab.history[tab.index].title = tab.title;
            renderAll(w);
            safariSave();
          } else if (data.kind === 'nav' && data.url) {
            navigate(w, tab, data.url);
          }
          return;
        }
      }
    }
  }

  function safariKeys(event) {
    if (!(event.metaKey || event.ctrlKey) || event.altKey) return;
    const key = event.key.toLowerCase();
    if (key === 'n' && event.shiftKey) {
      event.preventDefault();
      createSafariWindow({ private: true });
      return;
    }
    if (!safariFront || activeApp !== 'Safari') return;
    const w = safariFront;
    if (event.target && event.target.closest && event.target.closest('.safari-start input')) {
      if (key !== 't' && key !== 'w' && key !== 'n') return;
    }
    if (key === 't') { event.preventDefault(); newTab(w); }
    else if (key === 'n') { event.preventDefault(); createSafariWindow(); }
    else if (key === 'w') { event.preventDefault(); closeTab(w, w.active); }
    else if (key === 'l') { event.preventDefault(); focusAddress(w); }
    else if (key === 'r') { event.preventDefault(); safariReload(w); }
    else if (key === '[') { event.preventDefault(); safariBack(w); }
    else if (key === ']') { event.preventDefault(); safariForward(w); }
  }

  function restoreSafari() {
    try {
    const read = (key, store) => { try { return JSON.parse(store.getItem(key) || 'null'); } catch (err) { return null; } };
    const sources = [
      [read(SAFARI_KEY, localStorage), false],
      [read(SAFARI_PRIVATE_KEY, sessionStorage), true],
    ];
    for (const [data, priv] of sources) {
      if (!data || !Array.isArray(data.windows)) continue;
      for (const record of data.windows) {
        if (!record || !Array.isArray(record.tabs) || !record.tabs.length) continue;
        const w = createSafariWindow({
          left: Math.max(8, Math.min(Number(record.left) || 80, innerWidth - 320)),
          top: Math.max(8, Math.min(Number(record.top) || 70, innerHeight - 240)),
          width: Math.max(360, Math.min(Number(record.width) || 760, innerWidth - 40)),
          height: Math.max(260, Math.min(Number(record.height) || 520, innerHeight - 60)),
          private: priv,
        });
        for (const old of w.tabs) if (old.frame) old.frame.remove();
        w.tabs = record.tabs.map((saved) => {
          const tab = safariTab(w, saved.url, saved.title);
          if (Array.isArray(saved.history) && saved.history.length) {
            tab.history = saved.history;
            tab.index = Math.max(0, Math.min(Number(saved.index) || 0, saved.history.length - 1));
          }
          tab.url = saved.url || START_URL;
          tab.title = saved.title || '';
          return tab;
        });
        w.active = Math.max(0, Math.min(Number(record.active) || 0, w.tabs.length - 1));
        renderAll(w);
        if (record.min) setTimeout(() => { if (!w.el.hidden) minimizeDeskWindow(w.el); }, 420);
        const tab = w.tabs[w.active];
        if (tab.url !== START_URL) {
          const frame = ensureFrame(w, tab);
          frame.hidden = false;
          w.startEl.hidden = true;
          frame.src = `/api/proxy?url=${encodeURIComponent(tab.url)}`;
          tab.loading = true;
          startProgress(w);
        }
      }
    }
    } catch (err) { console.warn('safari restore failed', err); }
  }

  function openSafari() {
    const visible = safariWindows.find((w) => !w.el.hidden);
    if (visible) createSafariWindow();
    else if (safariWindows.length) { safariWindows[safariWindows.length - 1].el.hidden = false; focusSafari(safariWindows[safariWindows.length - 1]); }
    else createSafariWindow();
    bounceDock('safari');
  }

  function setupSafari() {
    window.addEventListener('message', onProxyMessage);
    document.addEventListener('keydown', safariKeys);
    restoreSafari();
    const params = new URLSearchParams(location.search);
    // 只有当前还没有恢复出任何窗口时才使用深链参数，避免刷新后重复开窗
    if (!safariWindows.length && (params.get('safari') === '1' || params.has('private'))) {
      const urls = (params.get('tabs') || params.get('u') || '').split('|').filter(Boolean);
      const w = createSafariWindow({
        private: params.get('private') === '1',
        left: params.get('x') ? Number(params.get('x')) : undefined,
        top: params.get('y') ? Number(params.get('y')) : undefined,
        width: params.get('w') ? Number(params.get('w')) : undefined,
        height: params.get('h') ? Number(params.get('h')) : undefined,
      });
      if (params.get('server') === '1') { w.serverSide = true; w.serverBtn.classList.add('on'); }
      urls.forEach((url, index) => {
        if (index === 0) navigate(w, w.tabs[0], url);
        else newTab(w, url);
      });
      if (params.get('w2')) {
        const w2 = createSafariWindow({
          private: params.get('p2') === '1',
          left: params.get('x2') ? Number(params.get('x2')) : 560,
          top: params.get('y2') ? Number(params.get('y2')) : 330,
          width: params.get('w2w') ? Number(params.get('w2w')) : 660,
          height: params.get('w2h') ? Number(params.get('w2h')) : 470,
        });
        navigate(w2, w2.tabs[0], params.get('w2'));
      }
    }
  }

  function setupStore() {
    document.querySelectorAll('#store .store-side nav button').forEach((button) => {
      button.addEventListener('click', () => switchStoreTab(button.dataset.tab));
    });
    let timer = 0;
    document.getElementById('store-search').addEventListener('input', (event) => {
      clearTimeout(timer);
      const term = event.target.value.trim();
      timer = setTimeout(() => {
        if (term) { switchStoreTab('discover'); loadCatalog(term); }
        else loadCatalog('');
      }, 320);
    });
    document.getElementById('store-search').addEventListener('keydown', (event) => {
      if (event.key === 'Escape') event.target.blur();
    });
    if (location.search.includes('store=1')) {
      setTimeout(() => openStore(location.search.includes('tab=installed') ? 'installed' : undefined), 700);
      const appId = new URLSearchParams(location.search).get('app');
      if (appId) setTimeout(() => showDetail(appId), 3200);
    }
  }

  let domZ = 100;
  const SPACE_KEY = 'pandadesk-space';
  let activeSpace = Number(localStorage.getItem(SPACE_KEY) || 1);
  function applySpace() {
    document.querySelectorAll('.desk-window').forEach((win) => {
      const space = Number(win.dataset.space || 1);
      win.classList.toggle('space-hidden', space !== activeSpace);
    });
    document.body.dataset.space = String(activeSpace);
    localStorage.setItem(SPACE_KEY, String(activeSpace));
  }
  function switchSpace(n) {
    activeSpace = Math.min(3, Math.max(1, n));
    applySpace();
  }
  // ---------- 窗口管理器：交通灯 / 最小化 / 缩放 / 层级 ----------

  const WIN_APP = {
    settings: 'system-preferences',
    store: 'appstore',
    finder: 'finder',
    calculator: 'calculator',
    notes: 'notes',
    reminders: 'reminders',
    preview: 'preview',
  };
  const APP_NAME = {
    finder: '访达',
    'system-preferences': '系统设置',
    appstore: 'App Store',
    safari: 'Safari',
    terminal: '终端',
    calculator: '计算器',
    notes: '备忘录',
    reminders: '提醒事项',
    preview: '预览',
    mousepad: '文本编辑器',
    launchpad: '启动台',
  };
  const MINIMIZED = new WeakMap();

  function domWindows() {
    return [...document.querySelectorAll('.desk-window')].filter((w) => !w.closest('#mission'));
  }

  function winAppId(el) {
    if (el.dataset.app) return el.dataset.app;
    if (WIN_APP[el.id]) return WIN_APP[el.id];
    if (el.classList.contains('safari-window')) return 'safari';
    return el.id || 'window';
  }

  function winTitle(el) {
    const t = el.querySelector('.win-title')?.textContent.trim();
    if (t) return t;
    if (el.classList.contains('safari-window')) return 'Safari';
    return APP_NAME[winAppId(el)] || 'PandaDesk';
  }

  function dockItemFor(app) {
    return document.querySelector(`#dock .dock-item[data-app="${app}"]`);
  }

  function dockAnchor(app) {
    const item = dockItemFor(app);
    if (!item) return { x: window.innerWidth / 2, y: window.innerHeight + 30 };
    const r = item.getBoundingClientRect();
    return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
  }

  // Dock 运行指示点：Finder 常驻，其余按“有窗口（含最小化）”点亮
  const TILE_COLOR = {
    finder: '#3d7bfd',
    launchpad: '#8e8e93',
    safari: '#0a84ff',
    terminal: '#1c1c1e',
    appstore: '#0a84ff',
    'system-preferences': '#9a9aa0',
    notes: '#f5c542',
    reminders: '#ff5a57',
    preview: '#5b8def',
    mousepad: '#a5a5aa',
    calculator: '#3c3c43',
  };

  function appLetterTile(app) {
    const color = TILE_COLOR[app] || '#6b7280';
    const letter = (APP_NAME[app] || app || '?').slice(0, 1).toUpperCase();
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="${color}"/><text x="32" y="43" font-family="-apple-system,'SF Pro Text','PingFang SC',sans-serif" font-size="30" font-weight="600" fill="#ffffff" text-anchor="middle">${letter}</text></svg>`;
    return `data:image/svg+xml;utf8,${encodeURIComponent(svg)}`;
  }

  function ensureDockDots() {
    document.querySelectorAll('#dock .dock-item').forEach((item) => {
      if (item.querySelector('.dot')) return;
      const dot = document.createElement('i');
      dot.className = 'dot';
      item.appendChild(dot);
    });
  }

  // 图标 404 时不再显示浏览器的“?”，换成 macOS 风格圆角色块
  let iconFallbackBound = false;
  function bindIconFallbacks() {
    if (iconFallbackBound) return;
    iconFallbackBound = true;
    document.addEventListener('error', (event) => {
      const img = event.target;
      if (!img || img.tagName !== 'IMG' || img.dataset.fellback === '1') return;
      if (!img.src.includes('/icons/')) return;
      img.dataset.fellback = '1';
      const host = img.closest('.dock-item, .desk-icon');
      const app = (host && (host.dataset.app || host.dataset.open)) || img.src.split('/icons/')[1] || 'app';
      img.src = appLetterTile(app);
    }, true);
  }

  const X11_DOCK = [
    { key: 'code', name: 'Code', icon: '/icons/code', match: /code/i },
    { key: 'mousepad', name: '文本编辑', icon: '/icons/mousepad', match: /mousepad/i },
  ];

  function x11WindowsOf(match) {
    const list = [...state.windows.values()].filter((w) => match.test(w.info.class || w.info.title || ''));
    return list;
  }

  function syncX11Dock() {
    const dock = document.getElementById('dock');
    if (!dock) return;
    const anchor = dock.querySelector('.dock-item[data-app="system-preferences"]');
    X11_DOCK.forEach((spec) => {
      const live = x11WindowsOf(spec.match);
      const minimized = [...minimizedX11.keys()].filter((id) => {
        const title = minimizedX11.get(id) || '';
        return spec.match.test(title) || spec.key === 'code' && /code/i.test(title);
      });
      const running = live.length > 0 || minimized.length > 0;
      let item = dock.querySelector(`.dock-item[data-x11app="${spec.key}"]`);
      if (!item) {
        item = document.createElement('div');
        item.className = 'dock-item x11-dock';
        item.dataset.x11app = spec.key;
        item.title = spec.name;
        const img = document.createElement('img');
        img.src = spec.icon;
        img.alt = '';
        img.addEventListener('error', () => { img.style.visibility = 'hidden'; item.classList.add('icon-missing'); });
        item.appendChild(img);
        const dot = document.createElement('i');
        dot.className = 'dot';
        item.appendChild(dot);
        if (anchor && anchor.parentElement == dock) dock.insertBefore(item, anchor);
        else dock.appendChild(item);
        if (typeof window.__pdBindDockItem === 'function') window.__pdBindDockItem(item);
      }
      item.classList.toggle('running', running);
      const dotEl = item.querySelector('.dot');
      if (dotEl) dotEl.style.opacity = running ? '1' : '';
      item.hidden = !running;
    });
  }

  function refreshDockState() {
    ensureDockDots();
    try { syncX11Dock(); } catch (err) { /* ignore */ }
    bindIconFallbacks();
    const running = new Set(['finder']);
    domWindows().forEach((w) => {
      if (!w.hidden || MINIMIZED.has(w)) running.add(winAppId(w));
    });
    if (state.windows.size || minimizedX11.size) running.add('terminal');
    document.querySelectorAll('#dock .dock-item').forEach((item) => {
      // X11 动态项（data-x11app）的 running 由 syncX11Dock 决定，这里不能覆盖。
      if (item.dataset.x11app) return;
      item.classList.toggle('running', running.has(item.dataset.app));
    });
  }

  function focusDeskWindow(el) {
    if (!el) return;
    domWindows().forEach((w) => w.classList.toggle('focused', w === el));
    el.style.zIndex = String(++domZ);
    setMenuBar(winTitle(el));
    refreshDockState();
  }

  function closeDeskWindow(el) {
    if (!el || el.hidden) return;
    el.classList.remove('focused', 'zoomed', 'minimized');
    el.dataset.zoomed = '0';
    el.dataset.minimized = '0';
    MINIMIZED.delete(el);
    el.style.transition = 'transform .16s ease, opacity .16s ease';
    el.style.transform = 'scale(.972)';
    el.style.opacity = '0';
    setTimeout(() => {
      el.hidden = true;
      el.style.transition = '';
      el.style.transform = '';
      el.style.opacity = '';
      if (typeof el._onClose === 'function') {
        try { el._onClose(); } catch (err) { console.warn('close hook failed', err); }
      }
      if (!domWindows().some((w) => !w.hidden)) setMenuBar('访达');
      refreshDockState();
    }, 170);
  }

  function minimizeDeskWindow(el) {
    if (!el || el.hidden) return;
    const r = el.getBoundingClientRect();
    const cx = r.left + r.width / 2;
    const cy = r.top + r.height / 2;
    const to = dockAnchor(winAppId(el));
    const dx = to.x - cx;
    const dy = to.y - cy;
    el.classList.remove('focused');
    el.dataset.minimized = '1';
    MINIMIZED.set(el, true);
    el.style.transformOrigin = `${cx - r.left}px ${cy - r.top}px`;
    el.style.transition = 'transform .3s cubic-bezier(.4,.05,.6,1), opacity .3s ease';
    el.style.transform = `translate(${dx}px, ${dy}px) scale(.06)`;
    el.style.opacity = '0';
    setTimeout(() => {
      if (el.dataset.minimized !== '1') return;
      el.hidden = true;
      el.classList.add('minimized');
      el.style.transition = '';
      el.style.transform = '';
      el.style.opacity = '';
      el.style.transformOrigin = '';
      if (!domWindows().some((w) => !w.hidden)) setMenuBar('访达');
      refreshDockState();
    }, 300);
  }

  function restoreDeskWindow(el) {
    if (!el) return;
    const wasMin = el.dataset.minimized === '1' || MINIMIZED.has(el);
    el.dataset.minimized = '0';
    el.classList.remove('minimized');
    MINIMIZED.delete(el);
    el.hidden = false;
    el.classList.remove('space-hidden');
    el.dataset.space = String(activeSpace);
    if (wasMin) {
      const r = el.getBoundingClientRect();
      const cx = r.left + Math.max(r.width, 1) / 2;
      const cy = r.top + Math.max(r.height, 1) / 2;
      const from = dockAnchor(winAppId(el));
      el.style.transition = 'none';
      el.style.transformOrigin = `${cx - r.left}px ${cy - r.top}px`;
      el.style.transform = `translate(${from.x - cx}px, ${from.y - cy}px) scale(.06)`;
      el.style.opacity = '0';
      requestAnimationFrame(() => {
        el.style.transition = 'transform .34s cubic-bezier(.16,.86,.24,1), opacity .22s ease';
        el.style.transform = '';
        el.style.opacity = '';
        setTimeout(() => {
          el.style.transition = '';
          el.style.transformOrigin = '';
        }, 360);
      });
    }
    focusDeskWindow(el);
  }

  function toggleZoom(el) {
    if (!el) return;
    const zoomed = el.dataset.zoomed === '1';
    el.style.transition =
      'left .22s cubic-bezier(.32,.72,.24,1), top .22s cubic-bezier(.32,.72,.24,1), width .22s cubic-bezier(.32,.72,.24,1), height .22s cubic-bezier(.32,.72,.24,1), border-radius .22s';
    if (zoomed) {
      let saved = {};
      try { saved = JSON.parse(el.dataset.zoomRect || '{}'); } catch (err) { saved = {}; }
      if (saved.left) el.style.left = saved.left;
      if (saved.top) el.style.top = saved.top;
      if (saved.width) el.style.width = saved.width;
      if (saved.height) el.style.height = saved.height;
      el.style.borderRadius = '';
      el.dataset.zoomed = '0';
      el.classList.remove('zoomed');
    } else {
      el.dataset.zoomRect = JSON.stringify({
        left: el.style.left,
        top: el.style.top,
        width: el.style.width,
        height: el.style.height,
      });
      const top = 28;
      const bottom = 92;
      el.style.left = '0px';
      el.style.top = `${top}px`;
      el.style.width = '100vw';
      el.style.height = `calc(100vh - ${top + bottom}px)`;
      el.style.borderRadius = '0px';
      el.dataset.zoomed = '1';
      el.classList.add('zoomed');
    }
    setTimeout(() => { el.style.transition = ''; }, 250);
  }

  function bindTitleDrag(el) {
    const bar = el.querySelector('.win-titlebar');
    if (!bar || bar.dataset.bound) return;
    bar.dataset.bound = '1';
    bar.addEventListener('pointerdown', (event) => {
      if (event.target.closest('.light')) return;
      if (event.button !== 0) return;
      const start = { x: event.clientX, y: event.clientY, left: el.offsetLeft, top: el.offsetTop };
      focusDeskWindow(el);
      let moved = false;
      const move = (ev) => {
        moved = true;
        el.style.left = `${Math.max(0, start.left + ev.clientX - start.x)}px`;
        el.style.top = `${Math.max(28, start.top + ev.clientY - start.y)}px`;
      };
      const up = () => {
        window.removeEventListener('pointermove', move);
        window.removeEventListener('pointerup', up);
        if (!moved) return;
        const all = {};
        domWindows().forEach((w) => {
          if (!w.id) return;
          all[w.id] = { left: w.offsetLeft, top: w.offsetTop };
        });
        try { localStorage.setItem('pandadesk-window-pos', JSON.stringify(all)); } catch (err) { /* ignore */ }
      };
      window.addEventListener('pointermove', move);
      window.addEventListener('pointerup', up);
    });
  }

  function initDeskWindow(el, opts = {}) {
    if (!el) return;
    if (opts.onClose) el._onClose = opts.onClose;
    if (el.dataset.wm === '1') return;
    el.dataset.wm = '1';

    const lights = el.querySelector('.lights');
    if (lights) {
      const red = lights.querySelector('.light.red');
      const yellow = lights.querySelector('.light.yellow');
      const green = lights.querySelector('.light.green');
      if (red) red.addEventListener('click', (e) => { e.stopPropagation(); closeDeskWindow(el); });
      if (yellow) yellow.addEventListener('click', (e) => { e.stopPropagation(); minimizeDeskWindow(el); });
      if (green) green.addEventListener('click', (e) => { e.stopPropagation(); toggleZoom(el); });
      // 交通灯不触发标题栏拖拽
      lights.addEventListener('pointerdown', (e) => {
        if (e.target.closest('.light')) e.stopPropagation();
      }, true);
    }

    el.addEventListener('pointerdown', () => focusDeskWindow(el), true);

    const bar = el.querySelector('.win-titlebar') || el.querySelector('.safari-bar');
    if (bar) {
      bar.addEventListener('dblclick', (event) => {
        if (event.target.closest('.light')) return;
        toggleZoom(el);
      });
    }
  }

  function setupDomWindows() {
    const savedPos = (() => {
      try { return JSON.parse(localStorage.getItem('pandadesk-window-pos') || '{}'); } catch (err) { return {}; }
    })();
    domWindows().forEach((win) => {
      const saved = savedPos[win.id];
      if (saved && !win.classList.contains('safari-window')) {
        win.style.left = `${saved.left}px`;
        win.style.top = `${saved.top}px`;
      }
      initDeskWindow(win);
      if (!win.classList.contains('safari-window')) bindTitleDrag(win);
      if (!win.hidden) return;
      // 隐藏窗口先打上“已最小化”以外的初始态
      win.dataset.minimized = '0';
      win.dataset.zoomed = '0';
    });
    // Safari 窗口建好后也要接同一套交通灯
    safariWindows.forEach((w) => {
      if (w.el) initDeskWindow(w.el, { onClose: () => closeSafariWindow(w) });
    });
    window.addEventListener('pandadesk:safari-window', (event) => {
      const el = event.detail && event.detail.el;
      if (!el) return;
      const owner = event.detail.owner;
      initDeskWindow(el, owner ? { onClose: () => closeSafariWindow(owner) } : {});
      refreshDockState();
    });
    refreshDockState();
  }


  // ---------- 自测（开发用：?selftest=1，结果写进页面与 title） ----------
  async function runSelfTest() {
    const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
    const out = [];
    const t = (name, ok, detail) => out.push({ name, ok: !!ok, detail: detail === undefined ? '' : detail });
    const rectOf = (sel) => document.querySelector(sel).getBoundingClientRect();
    const click = async (el, ms = 320) => {
      el.dispatchEvent(new MouseEvent('click', { bubbles: true }));
      await sleep(ms);
    };
    const zs = (id) => Number(document.getElementById(id).style.zIndex || 0);

    try {
      ['settings', 'finder', 'calculator'].forEach((id) => { document.getElementById(id).hidden = true; });
      openSettings();
      openFinder();
      openCalculator();
      await sleep(400);

      for (const id of ['settings', 'finder', 'calculator']) {
        const win = document.getElementById(id);
        focusDeskWindow(win);
        await sleep(360);
        const lights = [...win.querySelectorAll('.lights .light')];

        t(`${id} 交通灯无遮挡可点`, lights.every((l) => {
          const r = l.getBoundingClientRect();
          const el = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
          return !!el && (el === l || l.contains(el));
        }));

        await click(lights[0], 260);
        t(`${id} 红灯真关闭`, win.hidden === true && win.dataset.minimized === '0');
        revealWindow(win);
        await sleep(360);
        t(`${id} 红灯后可重新打开`, win.hidden === false);

        const beforeW = Math.round(parseFloat(win.style.width) || win.getBoundingClientRect().width);
        await click(lights[1], 100);
        t(`${id} 黄灯立即记录最小化`, win.dataset.minimized === '1' && !!MINIMIZED.has(win));
        await sleep(320);
        t(`${id} 最小化后隐藏`, win.hidden === true);
        const dockEl = document.querySelector(`#dock .dock-item[data-app="${winAppId(win)}"]`);
        if (!dockEl) restoreDeskWindow(win);
        if (dockEl) {
          t(`${id} 最小化后 Dock 有点`, dockEl.classList.contains('running'),
            getComputedStyle(dockEl.querySelector('.dot')).opacity);
          try {
            dockEl.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerId: 1 }));
          } catch (err) { /* setPointerCapture 在合成事件下会抛，忽略 */ }
          dockEl.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, pointerId: 1 }));
          await sleep(420);
        }
        t(`${id} 还原可见`, win.hidden === false && win.dataset.minimized === '0');
        await sleep(400);
        const afterW = Math.round(parseFloat(win.style.width) || win.getBoundingClientRect().width);
        t(`${id} 还原后宽度正常`, Math.abs(afterW - beforeW) <= 2, `${beforeW} -> ${afterW}`);
        t(`${id} 还原后获得焦点`, win.classList.contains('focused'));

        const before = { l: win.style.left, top: win.style.top, w: win.style.width, h: win.style.height };
        await click(lights[2], 300);
        t(`${id} 绿灯放大到工作区`, win.dataset.zoomed === '1'
          && win.style.width === '100vw' && win.style.height.includes('100vh'),
          `${win.style.width} ${win.style.height}`);
        await click(lights[2], 300);
        t(`${id} 绿灯还原原 rect`, win.dataset.zoomed === '0'
          && win.style.left === before.l && win.style.top === before.top
          && win.style.width === before.w && win.style.height === before.h);

        const bar = win.querySelector('.win-titlebar');
        bar.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }));
        await sleep(300);
        t(`${id} 双击标题栏缩放`, win.dataset.zoomed === '1');
        bar.dispatchEvent(new MouseEvent('dblclick', { bubbles: true }));
        await sleep(300);
        t(`${id} 双击标题栏还原`, win.dataset.zoomed === '0');

        const other = document.querySelector('.desk-window:not([hidden])');
        if (other) {
          focusDeskWindow(other);
          await sleep(60);
          t(`${id} 聚焦类唯一`, document.querySelectorAll('.desk-window.focused').length === 1);
          const z0 = zs(id);
          focusDeskWindow(win);
          await sleep(60);
          t(`${id} 聚焦提升层级`, zs(id) > z0, `${z0} -> ${zs(id)}`);
        }
      }

      t('聚焦窗口是 focused 类', document.querySelectorAll('.desk-window.focused').length === 1);
      const active = document.querySelector('.desk-window.focused');
      const inactive = [...document.querySelectorAll('.desk-window')].find((w) => !w.classList.contains('focused') && !w.hidden);
      if (active && inactive) {
        const a = getComputedStyle(active.querySelector('.light.red')).backgroundColor;
        const b = getComputedStyle(inactive.querySelector('.light.red')).backgroundColor;
        t('失焦窗口交通灯变灰', a !== b, `${a} vs ${b}`);
      }

      // ---------- Safari 窗口（动态创建 + 自己的关窗钩子） ----------
      const beforeCount = safariWindows.length;
      const sw = createSafariWindow({});
      await sleep(500);
      const sLights = [...sw.el.querySelectorAll('.lights .light')];
      t('Safari 三个交通灯就位', sLights.length === 3);
      sLights[1].dispatchEvent(new MouseEvent('click', { bubbles: true }));
      await sleep(420);
      t('Safari 黄灯最小化', sw.el.hidden === true && sw.el.dataset.minimized === '1');
      const sDock = document.querySelector('#dock .dock-item[data-app="safari"]');
      try { sDock.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerId: 1 })); } catch (err) { /* ignore */ }
      sDock.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, pointerId: 1 }));
      await sleep(500);
      t('Safari 点 Dock 还原', sw.el.hidden === false && sw.el.dataset.minimized === '0');
      sLights[2].dispatchEvent(new MouseEvent('click', { bubbles: true }));
      await sleep(320);
      t('Safari 绿灯放大', sw.el.dataset.zoomed === '1' && sw.el.style.width === '100vw');
      sLights[2].dispatchEvent(new MouseEvent('click', { bubbles: true }));
      await sleep(320);
      t('Safari 绿灯还原', sw.el.dataset.zoomed === '0' && sw.el.style.width !== '100vw');
      sLights[0].dispatchEvent(new MouseEvent('click', { bubbles: true }));
      await sleep(300);
      t('Safari 红灯真关闭', !sw.el.isConnected && safariWindows.length === beforeCount);

      // ---------- X11 窗口交通灯（canvas 自绘） ----------
      const wsAlive = () => !!state.ws && state.ws.readyState === 1;
      t('WebSocket 在线(开始)', wsAlive());
      for (let i = 0; i < 25 && state.windows.size === 0; i += 1) await sleep(200);
      t('X11 场景已到达', state.windows.size > 0, state.windows.size);
      const lightPoint = (win, index) => desktopToScreen(
        win.info.x + 14 + index * 20 + 6.5,
        win.info.y - TITLE_H + 8.5 + 6.5,
      );
      const tapLight = async (win, index, ms = 800) => {
        const p = lightPoint(win, index);
        const el = document.elementFromPoint(p.x, p.y);
        canvas.dispatchEvent(new PointerEvent('pointerdown', {
          bubbles: true, clientX: p.x, clientY: p.y, button: 0, pointerId: 1, isPrimary: true,
        }));
        canvas.dispatchEvent(new PointerEvent('pointerup', {
          bubbles: true, clientX: p.x, clientY: p.y, button: 0, pointerId: 1, isPrimary: true,
        }));
        await sleep(ms);
      };
      if (state.windows.size) {
        const pick = (re) => [...state.windows.values()].find((w) => re.test(w.info.title || ''));
        // 红灯：关掉 xeyes（可牺牲的示例程序）
        const eyes = pick(/xeyes/i);
        if (eyes) {
          const before = state.windows.size;
          await tapLight(eyes, 0, 2600);
          t('X11 红灯真关闭', !state.windows.has(eyes.info.id), `${before} -> ${state.windows.size}`);
        }
        // 黄灯：最小化 mousepad，再切回来
        const pad = pick(/mousepad|untitled/i);
        if (pad) {
          const before = pad.info;
          await tapLight(pad, 1, 1800);
          t('X11 黄灯最小化', !state.windows.has(before.id) && minimizedX11.has(before.id));
          send({ t: 'window_op', id: before.id, op: 'minimize' });
          minimizedX11.delete(before.id);
          await sleep(2600);
          const back = state.windows.get(before.id);
          t('X11 最小化可还原', !!back && back.info.w === before.w && back.info.h === before.h,
            back ? `${back.info.w}x${back.info.h}` : 'none');
        }
        // 绿灯：缩放 xclock，再还原
        const clock = pick(/xclock/i);
        if (clock) {
          const before = { x: clock.info.x, y: clock.info.y, w: clock.info.w, h: clock.info.h };
          await tapLight(clock, 2, 2200);
          const z = state.windows.get(clock.info.id);
          t('X11 绿灯放大', !!z && z.info.w >= 1200, z ? `${z.info.w}x${z.info.h}` : 'none');
          await tapLight(clock, 2, 2200);
          const r = state.windows.get(clock.info.id);
          t('X11 绿灯还原', !!r && r.info.w === before.w && r.info.h === before.h,
            r ? `${r.info.w}x${r.info.h} vs ${before.w}x${before.h}` : 'none');
        }
      }

      t('WebSocket 在线(结束)', wsAlive(), state.ws ? state.ws.readyState : 'no-ws');
      const cursorOf = (sel) => { const el = document.querySelector(sel); return el ? getComputedStyle(el).cursor : 'missing'; };
      t('body 是自绘 SVG 箭头', cursorOf('body').startsWith('url('));
      t('文本区是 I-beam', cursorOf('#note-text').startsWith('url('));
      t('Dock 是手型', cursorOf('#dock .dock-item').startsWith('url('));
      t('标题栏是箭头', cursorOf('#settings .win-titlebar').startsWith('url('));
      t('无 cursor:none 残留', cursorOf('body') !== 'none');

      let hoverRule = '';
      for (const sheet of [...document.styleSheets]) {
        let rules = [];
        try { rules = [...sheet.cssRules]; } catch (err) { rules = []; }
        for (const rule of rules) {
          if (rule.selectorText && /\.lights:hover/.test(rule.selectorText) && /::after/.test(rule.selectorText)) {
            hoverRule += rule.style.content;
          }
        }
      }
      t('交通灯整组 hover 出符号', /×/.test(hoverRule) && /−/.test(hoverRule), hoverRule.slice(0, 60));

      revealWindow(document.getElementById('settings'));
      await sleep(420);
      const barH = parseFloat(getComputedStyle(document.querySelector('#settings .win-titlebar')).height);
      const lightW = parseFloat(getComputedStyle(document.querySelector('#settings .lights .light')).width);
      t('标题栏 28px', Math.round(barH) === 28, barH);
      t('交通灯 12px', Math.round(lightW) === 12, lightW);
      t('UI 字体不是等宽', !/monospace/.test(getComputedStyle(document.body).fontFamily));
      t('Dock 图标无问号', [...document.querySelectorAll('#dock img')].every((img) => img.complete && img.naturalWidth > 0));
    } catch (err) {
      out.push({ name: '自测崩溃', ok: false, detail: String((err && err.stack) || err) });
    }
    const pass = out.filter((o) => o.ok).length;
    const pre = document.createElement('pre');
    pre.id = 'selftest-out';
    pre.style.display = 'none';
    pre.textContent = JSON.stringify({ pass, total: out.length, items: out });
    document.body.appendChild(pre);
    document.title = `SELFTEST ${pass}/${out.length}`;
  }

  let savedTheme = 'light';
  try { savedTheme = localStorage.getItem('pandadesk-theme') || 'light'; } catch (err) { /* ignore */ }
  if (location.search.includes('theme=dark')) savedTheme = 'dark';
  applyTheme(savedTheme);
  loadArt();
  setupChrome();
  setupSettings();
  restoreSettingsPrefs();
  setupHud();
  setupStore();
  setupFinderAndCalculator();
  setupNotes();
  setupRems();
  setupPreview();
  setupLaunchpad();
  setupMission();
  setupSpotlight();
  setupControlCenter();
  loadNotifications();
  renderNotifications();
  setupSafari();
  setupDesktopIcons();
  refreshDesktopIcons();
  applySpace();
  setupDomWindows();
  document.addEventListener('keydown', (event) => {
    if (!shortcutsEnabled) return;
    if ((event.metaKey || event.ctrlKey) && event.code === 'Space') {
      event.preventDefault();
      const spot = document.getElementById('spotlight');
      if (spot.hidden) openSpotlight(); else hideSpotlight();
      return;
    }
    if (event.ctrlKey && event.key === 'ArrowUp') { event.preventDefault(); openMission(); return; }
    if (event.ctrlKey && ['1', '2', '3'].includes(event.key)) { event.preventDefault(); switchSpace(Number(event.key)); return; }
    if (event.key === 'Escape') {
      document.getElementById('spotlight').hidden = true;
      document.getElementById('mission').hidden = true;
      document.getElementById('launchpad').hidden = true;
      document.getElementById('control-center').hidden = true;
      document.getElementById('notify-center').hidden = true;
    }
  });
  if (location.search.includes('settings')) {
    setTimeout(openSettings, 600);
  }
  if (location.search.includes('finder=1')) setTimeout(openFinder, 700);
  if (location.search.includes('calc=1')) setTimeout(openCalculator, 700);
  if (location.search.includes('store=1')) {
    setTimeout(() => {
      openStore();
      if (location.search.includes('tab=sources')) document.querySelector('#store nav button[data-tab="sources"]')?.click();
    }, 600);
  }
  // 预览/验收用：?open=finder,calc,safari,notes,reminders,preview,store,settings
  {
    const openParam = new URLSearchParams(location.search).get('open');
    if (openParam) {
      const map = {
        finder: openFinder,
        calc: openCalculator,
        calculator: openCalculator,
        store: () => openStore(),
        appstore: () => openStore(),
        settings: openSettings,
        notes: openNotes,
        reminders: openRems,
        preview: () => openExtra('preview'),
        safari: openSafari,
        launchpad: openLaunchpad,
      };
      openParam.split(',').map((s) => s.trim()).filter(Boolean).forEach((key, index) => {
        const fn = map[key];
        if (fn) setTimeout(fn, 650 + index * 260);
      });
    }
  }
  if (location.search.includes('selftest')) setTimeout(runSelfTest, 1000);
  requestDraw();

  /* ---------------- 会话恢复 / 状态上报 / 菜单命令桥 ---------------- */

  let authToken = localStorage.getItem('pandadesk-token') || '';
  let stateSignature = '';
  let stateTimer = 0;

  const APP_OPENERS = {
    finder: { id: 'finder', open: () => openFinder() },
    settings: { id: 'settings', open: () => openSettings() },
    store: { id: 'store', open: () => openStore() },
    appstore: { id: 'appstore', open: () => openStore() },
    notes: { id: 'notes', open: () => openNotes() },
    reminders: { id: 'reminders', open: () => openRems() },
    calculator: { id: 'calculator', open: () => openCalculator() },
    calc: { id: 'calculator', open: () => openCalculator() },
    preview: { id: 'preview', open: () => openExtra('preview') },
  };
  const APP_OF_ID = { settings: 'settings', store: 'store', finder: 'finder', calculator: 'calculator', notes: 'notes', reminders: 'reminders', preview: 'preview' };

  function windowSnapshot() {
    const out = [];
    for (const el of domWindows()) {
      if (!el || el.id === 'launchpad') continue;
      const isSafari = el.classList.contains('safari-window');
      if (isSafari) continue; // Safari 窗口另有 safari 数组，避免重复
      const r = el.getBoundingClientRect();
      if (r.width < 60 || r.height < 40) continue;
      out.push({
        app: winAppId(el),
        title: (el.querySelector('.win-title')?.textContent || '').trim(),
        x: Math.round(parseFloat(el.style.left) || r.left),
        y: Math.round(parseFloat(el.style.top) || r.top),
        w: Math.round(parseFloat(el.style.width) || r.width),
        h: Math.round(parseFloat(el.style.height) || r.height),
        z: Number(el.style.zIndex) || 0,
        minimized: MINIMIZED.get(el) === true || el.hidden === true,
      });
    }
    return out;
  }

  function iconSnapshot() {
    return [...document.querySelectorAll('#desktop-icons .desk-icon')].map((el, i) => {
      const r = el.getBoundingClientRect();
      return { app: el.dataset.open || el.dataset.app || `icon-${i}`, name: el.querySelector('span')?.textContent || '', x: Math.round(r.left), y: Math.round(r.top) };
    });
  }

  function safariSnapshot() {
    return safariWindows.map((w) => ({
      url: (w.tabs[w.active] && w.tabs[w.active].url) || START_URL,
      title: (w.tabs[w.active] && w.tabs[w.active].title) || '',
      active: w === safariFront,
    }));
  }

  function reportWindowState(force) {
    const payload = {
      t: 'window_state',
      windows: windowSnapshot(),
      theme: document.body.dataset.theme || 'light',
      icons: iconSnapshot(),
      safari: safariSnapshot(),
      dock: [...document.querySelectorAll('#dock .dock-item')].map((el) => el.dataset.app).filter(Boolean),
      active: (activeApp && MENUBAR_ID[activeApp]) || null,
    };
    const sig = JSON.stringify(payload);
    if (!force && sig === stateSignature) return;
    stateSignature = sig;
    if (state.ws && state.ws.readyState === 1) send(payload);
  }

  function markStateDirty() {
    clearTimeout(stateTimer);
    stateTimer = setTimeout(() => reportWindowState(false), 500);
  }

  function startStateWatch() {
    setInterval(() => reportWindowState(false), 2000);
    window.addEventListener('resize', markStateDirty);
    for (const ev of ['pandadesk:safari-window']) window.addEventListener(ev, markStateDirty);
  }

  function applyResume(snap) {
    if (!snap || !Array.isArray(snap.windows)) return;
    if (snap.theme && snap.theme !== document.body.dataset.theme && typeof applyTheme === 'function') applyTheme(snap.theme);
    const restoredSafari = Array.isArray(snap.safari) ? snap.safari : [];
    for (const w of snap.windows) {
      const spec = APP_OPENERS[w.app];
      if (!spec) continue;
      const el = document.getElementById(spec.id);
      if (!el) continue;
      try { spec.open(); } catch (err) { /* ignore */ }
      el.hidden = false;
      el.style.left = `${w.x}px`;
      el.style.top = `${w.y}px`;
      el.style.width = `${w.w}px`;
      el.style.height = `${w.h}px`;
      el.style.zIndex = String(w.z || 10);
      if (w.minimized) {
        MINIMIZED.set(el, true);
        el.hidden = true;
        el.classList.remove('focused');
      }
    }
    if (snap.active) setMenuBar(APP_NAME[snap.active] || '访达');
    // Safari：浏览器本地存档已恢复时不重复创建
    if (restoredSafari.length && !safariWindows.length) {
      for (const t of restoredSafari) { try { openSafari({ url: t.url }); } catch (err) { /* ignore */ } }
    }
    refreshDockState();
    markStateDirty();
    window.PandaUI?.toast?.('已恢复上次会话');
  }

  // 菜单栏 → 真正执行
  function x11Op(id, op) {
    const win = state.windows.get(Number(id));
    if (win) sendWindowOp(win, op);
    // 关掉 / 收起之后焦点不再属于该 X11 窗口，菜单栏落回最前 DOM 应用
    if (op === 'close' || op === 'minimize') {
      if (state.focus === Number(id)) state.focus = 0;
      const front = domWindows().find((w) => w.classList.contains('focused') && !w.hidden);
      setMenuBar(front ? winTitle(front) : '访达');
      markStateDirty();
    }
  }

  window.PandaDeskCommand = {
    newWindow(app) {
      const spec = APP_OPENERS[app];
      if (spec) { spec.open(); markStateDirty(); return; }
      if (app === 'terminal') { runDesktopApp('terminal'); markStateDirty(); return; }
      if (app === 'mousepad') { runDesktopApp('mousepad'); markStateDirty(); return; }
      if (app === 'safari') { openSafari(); markStateDirty(); return; }
    },
    closeFocused() {
      if (state.focus && state.windows.has(state.focus)) { x11Op(state.focus, 'close'); return; }
      const el = domWindows().find((w) => w.classList.contains('focused'));
      if (el) closeDeskWindow(el);
    },
    minimizeFocused() {
      if (state.focus && state.windows.has(state.focus)) { x11Op(state.focus, 'minimize'); return; }
      const el = domWindows().find((w) => w.classList.contains('focused'));
      if (el) minimizeDeskWindow(el);
    },
    zoomFocused() {
      if (state.focus && state.windows.has(state.focus)) { x11Op(state.focus, 'maximize'); return; }
      const el = domWindows().find((w) => w.classList.contains('focused'));
      if (el) toggleZoom(el);
    },
    toggleFullscreen() { this.zoomFocused(); },
    quit(app) {
      for (const el of domWindows()) {
        if (winAppId(el) === app && APP_OF_ID[el.id]) { try { closeDeskWindow(el); } catch (err) { /* ignore */ } }
      }
      if (app === 'safari') { while (safariWindows.length) { try { closeSafariWindow(safariWindows[0]); } catch (err) { break; } } }
      markStateDirty();
    },
    preferences(app) {
      if (app === 'finder' || app === 'safari' || app === 'system-preferences') { openSettings(); showPane('appearance'); markStateDirty(); return; }
      window.PandaUI?.toast?.(`${APP_NAME[app] || app} 的偏好设置暂未提供`);
    },
    aboutApp(app) {
      if (app === 'finder' || app === 'system-preferences') { window.PandaUI?.openAbout?.(); return; }
      window.PandaUI?.toast?.(`${APP_NAME[app] || app} · PandaDesk 工作站`);
    },
    x11Op,
    lock() { window.PandaUI?.lock?.(); },
    logout() { window.PandaUI?.logout?.(); },
    restoreMinimized(app) { const el = document.getElementById(app === 'system-preferences' ? 'settings' : app); if (el) restoreDeskWindow(el); },
  };

  // 快捷键兜底（PandaUI 也会发，这里保证 DOM 应用一定能响应）
  window.addEventListener('keydown', (event) => {
    if (!event.metaKey) return;
    const cmd = window.PandaDeskCommand;
    if (event.code === 'KeyW' && !event.shiftKey) { event.preventDefault(); cmd.closeFocused(); }
    else if (event.code === 'KeyQ') { event.preventDefault(); cmd.quit((activeApp && MENUBAR_ID[activeApp]) || 'finder'); }
    else if (event.code === 'KeyM' && !event.shiftKey) { event.preventDefault(); cmd.minimizeFocused(); }
    else if (event.code === 'Comma') { event.preventDefault(); cmd.preferences((activeApp && MENUBAR_ID[activeApp]) || 'finder'); }
  }, true);

  const gated = !/[?&](selftest|envtest)/.test(location.search);
  if (gated && window.PandaUI && typeof window.PandaUI.requireLogin === 'function') {
    window.PandaUI.requireLogin((token) => {
      authToken = token || localStorage.getItem('pandadesk-token') || '';
      connect();
      startStateWatch();
    });
  } else {
    connect();
    startStateWatch();
  }
})();
