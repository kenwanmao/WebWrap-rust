/* WebWrap 打包器前端（vanilla JS，经 withGlobalTauri 暴露的 window.__TAURI__ 调用 Rust 命令） */
(function () {
  const t = window.__TAURI__;
  if (!t) {
    document.body.innerHTML = '<p style="padding:40px;color:#b91c1c">Tauri API 未注入（withGlobalTauri 未开启？）</p>';
    return;
  }
  const invoke = t.core.invoke;
  const listen = t.event.listen;

  const $ = (id) => document.getElementById(id);
  const state = {
    mode: 'local',
    dir: '',
    file: '',
    entry: '',
    url: '',
    splashPath: '',
    iconPath: '',
    outPath: '',
    packing: false,
    outAuto: false,
    desktop: '',
  };

  function sanitizeName(s) {
    const v = String(s)
      .replace(/[\\/:*?"<>|\r\n\t]+/g, ' ')
      .replace(/\s+/g, ' ')
      .trim()
      .slice(0, 60)
      .trim();
    return v || 'app';
  }

  async function applyAutoOut(title) {
    const dd = await invoke('desktop_dir');
    if (!dd || !title) return;
    state.desktop = dd;
    const base = dd.replace(/[\\/]+$/, '');
    state.outPath = base + '\\' + sanitizeName(title) + '.exe';
    $('outPath').value = state.outPath;
    state.outAuto = true;
  }

  // ---------- 侧栏导航：单页滚动 + 锚点跳转 ----------
  const content = $('content');
  const secIds = ['sec-source', 'sec-window', 'sec-appearance', 'sec-protect', 'sec-output'];
  const secs = secIds.map($);
  const navBtns = Array.from(document.querySelectorAll('.nav-item'));

  function setActive(id) {
    navBtns.forEach((b) => b.classList.toggle('is-active', b.dataset.target === id));
  }
  function secTop(el) {
    return el.getBoundingClientRect().top - content.getBoundingClientRect().top + content.scrollTop;
  }

  navBtns.forEach((btn) => {
    btn.addEventListener('click', () => {
      const el = $(btn.dataset.target);
      if (!el) return;
      content.scrollTo({ top: Math.max(0, secTop(el) - 10), behavior: 'smooth' });
    });
  });

  // 滚动跟随高亮：取视口顶部所在/最近的分区
  content.addEventListener('scroll', () => {
    const st = content.scrollTop;
    let cur = secs[0].id;
    for (const s of secs) {
      if (secTop(s) - 42 <= st) cur = s.id;
    }
    // 已滚到接近底部时，强制高亮最后一项
    if (content.scrollTop + content.clientHeight >= content.scrollHeight - 8) cur = secs[secs.length - 1].id;
    setActive(cur);
  }, { passive: true });
  setActive(secs[0].id);

  // ---------- 来源 tabs ----------
  function setTab(mode) {
    state.mode = mode;
    document.querySelectorAll('.tab').forEach((b) => b.classList.toggle('is-active', b.dataset.mode === mode));
    document.querySelectorAll('.panel').forEach((p) => p.classList.toggle('hidden', p.dataset.panel !== mode));
  }
  document.querySelectorAll('.tab').forEach((tab) => {
    tab.addEventListener('click', () => setTab(tab.dataset.mode));
  });

  // ---------- toast / status ----------
  let toastTimer = null;
  function toast(msg, isErr) {
    const el = $('toast');
    el.textContent = msg;
    el.classList.toggle('err', !!isErr);
    el.classList.remove('hidden');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.add('hidden'), 4000);
  }
  function status(msg, cls) {
    const el = $('status');
    el.textContent = msg;
    el.className = 'status' + (cls ? ' ' + cls : '');
  }

  // ---------- meta ----------
  invoke('app_meta').then((m) => { $('ver').textContent = 'v' + m.version; }).catch(() => {});

  // ---------- 来源：本地目录（选目录 → 自动识别入口（index.html 优先，否则按排序取首个 HTML） → 自动取标题 → 默认桌面输出） ----------
  async function onFolderPicked(dir) {
    state.dir = dir;
    $('folder').value = dir;
    const entries = await invoke('scan_entries', { dir });
    const sel = $('entry');
    sel.innerHTML = '';
    if (!entries.length) {
      sel.innerHTML = '<option value="">目录中未找到 HTML 文件</option>';
      state.entry = '';
      if (state.outAuto) {
        $('title').value = '';
        state.outPath = '';
        $('outPath').value = '';
        state.outAuto = false;
      }
      return;
    }
    entries.forEach((e) => {
      const opt = document.createElement('option');
      opt.value = e;
      opt.textContent = e;
      sel.appendChild(opt);
    });
    // 后端已把首选入口（index.html 优先）放在首位
    state.entry = entries[0];
    sel.value = state.entry;
    // 自动识别网页 <title> 预填应用标题；取不到时退回入口文件名
    let t = await invoke('page_title', { dir, entry: state.entry });
    t = ((t || '').trim() || state.entry.split('/').pop().replace(/\.html?$/i, '')).trim();
    if (t) {
      $('title').value = t;
      await applyAutoOut(t);
    }
  }

  // 内部自动化验证钩子：绕过原生对话框直接驱动选择后的完整链路
  window.__ww_test = { onFolderPicked, sanitizeName };

  $('pickFolder').addEventListener('click', async () => {
    const dir = await invoke('pick_folder');
    if (dir) await onFolderPicked(dir);
  });

  // ---------- 来源：单个 HTML 文件 ----------
  async function onFilePicked(path) {
    state.file = path;
    $('htmlFile').value = path;
    const fileName = path.split(/[\\/]/).pop() || '';
    const parent = path.replace(/[\\/][^\\/]+$/, '');
    const t = await invoke('page_title', { dir: parent, entry: fileName });
    if (t && t.trim()) {
      $('title').value = t.trim();
      await applyAutoOut(t.trim());
    }
  }
  window.__ww_test.onFilePicked = onFilePicked;

  $('pickHtml').addEventListener('click', async () => {
    const p = await invoke('pick_html_file');
    if (p) await onFilePicked(p);
  });

  // ---------- 拖拽导入 / Ctrl+V 粘贴导入 ----------
  async function handleIncomingPath(p) {
    if (!p) return;
    const info = await invoke('path_info', { path: p });
    if (info.kind === 'dir') {
      setTab('local');
      await onFolderPicked(p);
      toast('已导入文件夹：' + p);
    } else if (info.kind === 'html') {
      setTab('file');
      await onFilePicked(p);
      toast('已导入 HTML：' + p);
    } else if (info.kind === 'file') {
      toast('仅支持文件夹或 .html 文件，已忽略：' + p, true);
    } else {
      toast('路径不存在：' + p, true);
    }
  }
  window.__ww_test.handleIncomingPath = handleIncomingPath;

  listen('tauri://drag-enter', () => $('dropMask').classList.remove('hidden'));
  listen('tauri://drag-leave', () => $('dropMask').classList.add('hidden'));
  listen('tauri://drag-drop', async (e) => {
    $('dropMask').classList.add('hidden');
    const paths = (e.payload && e.payload.paths) || [];
    if (paths.length) await handleIncomingPath(paths[0]);
  });

  document.addEventListener('paste', async (e) => {
    const el = e.target;
    const editable = el && (el.isContentEditable || ((el.tagName === 'INPUT' || el.tagName === 'TEXTAREA') && !el.readOnly));
    const text = (e.clipboardData ? e.clipboardData.getData('text') : '') || '';
    const first = text
      .split(/\r?\n/)
      .map((s) => s.trim().replace(/^"|"$/g, ''))
      .find(Boolean);
    if (!first) {
      // 资源管理器复制文件夹时粘贴事件里常常没有路径文本 → 改读原生剪贴板（CF_HDROP）
      const paths = await invoke('clipboard_paths').catch(() => []);
      if (paths && paths.length) {
        e.preventDefault();
        await handleIncomingPath(paths[0]);
      }
      return;
    }
    if (editable) return; // 输入框内的普通文本粘贴不拦截
    e.preventDefault();
    await handleIncomingPath(first);
  });

  $('entry').addEventListener('change', () => { state.entry = $('entry').value; });

  // ---------- 标题变化 → 同步默认 exe 名（仅当输出路径仍是自动填充状态） ----------
  $('title').addEventListener('input', () => {
    if (!state.outAuto || !state.desktop) return;
    const base = state.desktop.replace(/[\\/]+$/, '');
    state.outPath = base + '\\' + sanitizeName($('title').value) + '.exe';
    $('outPath').value = state.outPath;
  });

  // ---------- 输出 ----------
  $('pickOut').addEventListener('click', async () => {
    const title = $('title').value.trim() || (state.mode === 'url' ? 'app' : (state.entry || 'app').replace(/\.html?$/i, ''));
    const safe = title.replace(/[\\/:*?"<>|]/g, '_').slice(0, 40) || 'app';
    const p = await invoke('pick_save_path', { defaultName: safe + '.exe' });
    if (p) {
      state.outPath = p;
      $('outPath').value = p;
      state.outAuto = false;
    }
  });

  // ---------- 外观 ----------
  // 缩略图：读本地图片转 data URI 预览；无法解码时保持占位图形
  async function setThumb(id, path) {
    const el = $(id);
    if (!path) {
      el.classList.remove('has-img');
      el.innerHTML = PLACEHOLDER;
      return;
    }
    const uri = await invoke('file_preview', { path }).catch(() => null);
    if (uri) {
      el.classList.add('has-img');
      el.innerHTML = '';
      const img = document.createElement('img');
      img.src = uri;
      img.alt = '';
      el.appendChild(img);
    } else {
      el.classList.remove('has-img');
      el.innerHTML = PLACEHOLDER;
    }
  }
  const PLACEHOLDER =
    '<svg width="18" height="18" viewBox="0 0 24 24" fill="none" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="2" stroke="currentColor" stroke-width="1.6"/><circle cx="8.5" cy="9.5" r="1.4" fill="currentColor"/><path d="M4 17l4.5-4.5 3 3L15 12l5 5" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/></svg>';

  async function applyIcon(path) {
    state.iconPath = path;
    $('icon').value = path;
    await setThumb('iconThumb', path);
  }
  window.__ww_test.applyIcon = applyIcon;

  $('pickIcon').addEventListener('click', async () => {
    const p = await invoke('pick_icon');
    if (p) await applyIcon(p);
  });
  $('clearIcon').addEventListener('click', async () => {
    await applyIcon('');
  });

  $('pickSplash').addEventListener('click', async () => {
    const p = await invoke('pick_splash');
    if (p) {
      state.splashPath = p;
      $('splash').value = p;
      await setThumb('splashThumb', p);
    }
  });
  $('clearSplash').addEventListener('click', async () => {
    state.splashPath = '';
    $('splash').value = '';
    await setThumb('splashThumb', '');
  });

  // ---------- 进度 ----------
  listen('pack-progress', (e) => {
    const { message, done, total } = e.payload;
    const pct = total > 0 ? Math.round((done / total) * 100) : 0;
    $('bar').style.width = pct + '%';
    status(message + '…');
  });

  // ---------- 打包 ----------
  $('packBtn').addEventListener('click', async () => {
    if (state.packing) return;
    const params = {
      mode: state.mode,
      dir: state.dir,
      file: state.file,
      url: $('url').value.trim(),
      entry: state.entry,
      title: $('title').value.trim(),
      width: Number($('width').value) || 1200,
      height: Number($('height').value) || 800,
      maximized: $('maximized').checked,
      fullscreen: $('fullscreen').checked,
      resizable: $('resizable').checked,
      splashPath: state.splashPath,
      iconPath: state.iconPath,
      protect: $('protect').checked,
      outPath: state.outPath,
    };
    if (params.mode === 'local' && !params.dir) return toast('请先选择网页目录', true);
    if (params.mode === 'local' && !params.entry) return toast('目录中未找到 HTML 文件', true);
    if (params.mode === 'file' && !params.file) return toast('请先选择要打包的 HTML 文件', true);
    if (params.mode === 'url' && !/^https?:\/\//.test(params.url)) return toast('网址需以 http:// 或 https:// 开头', true);
    if (!params.outPath) return toast('请选择输出 exe 的保存位置', true);

    state.packing = true;
    $('packBtn').disabled = true;
    $('progress').classList.remove('hidden');
    $('bar').style.width = '0%';
    status('开始打包…');
    try {
      const o = await invoke('pack_cmd', { params });
      status(
        `完成：${o.fileCount} 个文件 · ${o.sizeBytes} 字节 · ${o.elapsedMs} ms${o.encrypted ? ' · 已加密' : ''}${o.iconPatched ? ' · 图标已替换' : ''}${o.versionPatched ? ' · 名称已改写' : ''}${o.iconNote ? ' · ' + o.iconNote : ''}`,
        'ok'
      );
      $('bar').style.width = '100%';
      toast('打包完成：' + o.outPath);
    } catch (err) {
      status('打包失败', 'err');
      toast(String(err), true);
    } finally {
      state.packing = false;
      $('packBtn').disabled = false;
    }
  });

  // ---------- 关于 ----------
  $('openAbout').addEventListener('click', () => $('aboutMask').classList.remove('hidden'));
  $('closeAbout').addEventListener('click', () => $('aboutMask').classList.add('hidden'));
  $('aboutMask').addEventListener('click', (e) => {
    if (e.target === $('aboutMask')) $('aboutMask').classList.add('hidden');
  });
})();
