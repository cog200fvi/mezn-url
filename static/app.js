'use strict';

const $ = (id) => document.getElementById(id);

const state = {
  links: [],
  total: 0,
  page: 1,
  pageSize: [12, 24, 48, 96].includes(Number(localStorage.getItem('mezn-page-size')))
    ? Number(localStorage.getItem('mezn-page-size')) : 24,
  q: '',
  tagIds: new Set(),
  sort: localStorage.getItem('mezn-sort') || 'smart',
  view: localStorage.getItem('mezn-view') || 'list',
  tags: [],
  selected: -1,
  loading: false,
};

// ---------- helpers ----------

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined && text !== null) node.textContent = text;
  return node;
}

async function api(path, options = {}) {
  const headers = { 'x-mezn-request': '1', ...(options.headers || {}) };
  if (options.body && typeof options.body === 'string') {
    headers['content-type'] = 'application/json';
  }
  const resp = await fetch(path, { ...options, headers });
  let data = null;
  try { data = await resp.json(); } catch { /* empty body */ }
  if (!resp.ok) {
    const err = new Error((data && data.error) || ('请求失败 HTTP ' + resp.status));
    err.status = resp.status;
    err.data = data;
    throw err;
  }
  return data;
}

function toast(message, isError = false, actionLabel = null, actionFn = null) {
  const box = el('div', 'toast' + (isError ? ' error' : ''));
  box.appendChild(el('span', null, message));
  if (actionLabel && actionFn) {
    const btn = el('button', null, actionLabel);
    btn.type = 'button';
    btn.addEventListener('click', () => { actionFn(); box.remove(); });
    box.appendChild(btn);
  }
  $('toasts').appendChild(box);
  setTimeout(() => box.remove(), isError ? 6000 : 3500);
}

function hostHue(host) {
  let h = 0;
  for (const c of host || '?') h = (h * 31 + c.codePointAt(0)) % 360;
  return h;
}

function iconNode(iconPath, title, host, className) {
  const box = el('div', className);
  if (iconPath) {
    const img = document.createElement('img');
    img.src = '/icons/' + iconPath;
    img.alt = '';
    img.loading = 'lazy';
    img.addEventListener('error', () => {
      img.remove();
      box.textContent = letterFor(title, host);
      box.style.background = glassBg(host);
    });
    box.appendChild(img);
  } else {
    box.textContent = letterFor(title, host);
    box.style.background = glassBg(host);
  }
  return box;
}

function glassBg(host) {
  const h = hostHue(host);
  return 'linear-gradient(135deg, hsla(' + h + ', 72%, 66%, .82), '
    + 'hsla(' + ((h + 45) % 360) + ', 70%, 52%, .78))';
}

function letterFor(title, host) {
  const source = (title || host || '?').trim();
  return source ? source[0].toUpperCase() : '?';
}

function fmtDate(ts) {
  if (!ts) return '—';
  return new Date(ts * 1000).toLocaleString('zh-CN', {
    year: 'numeric', month: '2-digit', day: '2-digit',
    hour: '2-digit', minute: '2-digit',
  });
}

function debounce(fn, ms) {
  let timer = null;
  return (...args) => {
    clearTimeout(timer);
    timer = setTimeout(() => fn(...args), ms);
  };
}

// ---------- theme / view / sort ----------

function initTheme() {
  const saved = localStorage.getItem('mezn-theme');
  const dark = saved ? saved === 'dark'
    : window.matchMedia('(prefers-color-scheme: dark)').matches;
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
}

function toggleTheme() {
  const next = document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark';
  document.documentElement.dataset.theme = next;
  localStorage.setItem('mezn-theme', next);
}

// Desktop keeps grid + list (default list); mobile is list-only.
function applyView() {
  const view = window.innerWidth <= 860 ? 'list' : state.view;
  $('grid').classList.toggle('list', view === 'list');
  $('viewGrid').classList.toggle('active', view === 'grid');
  $('viewList').classList.toggle('active', view === 'list');
}

// ---------- search overlay ----------

function openSearch() {
  $('searchOverlay').hidden = false;
  $('search').focus();
  $('search').select();
}
function closeSearch() {
  $('searchOverlay').hidden = true;
  $('search').blur();
}

// ---------- tags panel ----------

function groupOrder(group) {
  if (group === '@') return 0;
  if (group === '#') return 100;
  return group.charCodeAt(0);
}

async function loadTags() {
  const data = await api('/api/tags');
  state.tags = data.tags;
  const valid = new Set(state.tags.map((t) => t.id));
  for (const id of [...state.tagIds]) {
    if (!valid.has(id)) state.tagIds.delete(id);
  }
  renderTags();
}

function renderTags() {
  const container = $('tagGroups');
  container.replaceChildren();
  if (state.tags.length === 0) {
    container.appendChild(el('p', 'hint', '还没有标签。添加 URL 时输入标签即可创建，中文标签会自动按拼音分组。'));
  }
  const groups = new Map();
  for (const tag of state.tags) {
    if (!groups.has(tag.group)) groups.set(tag.group, []);
    groups.get(tag.group).push(tag);
  }
  const sortedGroups = [...groups.entries()]
    .sort((a, b) => groupOrder(a[0]) - groupOrder(b[0]));
  for (const [group, tags] of sortedGroups) {
    const section = el('div', 'tag-group');
    section.appendChild(el('div', 'tag-group-letter', group));
    const cloud = el('div', 'tag-cloud');
    for (const tag of tags) {
      const btn = el('button', 'cloud-tag' + (state.tagIds.has(tag.id) ? ' selected' : ''));
      btn.type = 'button';
      btn.appendChild(document.createTextNode(tag.name));
      btn.appendChild(el('span', 'count', String(tag.count)));
      btn.addEventListener('click', () => toggleTagFilter(tag.id));
      cloud.appendChild(btn);
    }
    section.appendChild(cloud);
    container.appendChild(section);
  }
  renderActiveFilters();
}

function renderActiveFilters() {
  const wrap = $('activeFilters');
  wrap.replaceChildren();
  $('railSearch').classList.toggle('active', state.q !== '');
  if (state.q) {
    const chip = el('button', 'tag-chip', '“' + state.q + '” ✕');
    chip.type = 'button';
    chip.title = '清除搜索';
    chip.addEventListener('click', () => {
      $('search').value = '';
      state.q = '';
      renderActiveFilters();
      loadLinks(true);
    });
    wrap.appendChild(chip);
  }
  for (const id of state.tagIds) {
    const tag = state.tags.find((t) => t.id === id);
    if (!tag) continue;
    const chip = el('button', 'tag-chip', '#' + tag.name + ' ✕');
    chip.type = 'button';
    chip.addEventListener('click', () => toggleTagFilter(id));
    wrap.appendChild(chip);
  }
}

function toggleTagFilter(id) {
  if (state.tagIds.has(id)) state.tagIds.delete(id);
  else state.tagIds.add(id);
  renderTags();
  loadLinks(true);
}

// ---------- links list ----------

function totalPages() {
  return Math.max(1, Math.ceil(state.total / state.pageSize));
}

// reset=true goes back to page 1 (search/filter/sort changed);
// reset=false reloads the current page (after edit/delete/pin, page turns).
async function loadLinks(reset) {
  if (state.loading) return;
  state.loading = true;
  if (reset) state.page = 1;
  state.selected = -1;
  $('loading').hidden = state.links.length > 0;
  try {
    for (;;) {
      const params = new URLSearchParams({
        q: state.q,
        tags: [...state.tagIds].join(','),
        sort: state.sort,
        limit: String(state.pageSize),
        offset: String((state.page - 1) * state.pageSize),
      });
      const data = await api('/api/links?' + params.toString());
      state.total = data.total;
      // e.g. deleted the last item of the last page: step back a page
      if (data.links.length === 0 && state.total > 0 && state.page > totalPages()) {
        state.page = totalPages();
        continue;
      }
      state.links = data.links;
      break;
    }
    renderLinks();
  } catch (err) {
    toast(err.message, true);
  } finally {
    state.loading = false;
    $('loading').hidden = true;
  }
}

function goToPage(page) {
  const target = Math.min(Math.max(1, page), totalPages());
  if (target === state.page || state.loading) return;
  state.page = target;
  loadLinks(false).then(() => window.scrollTo({ top: 0, behavior: 'smooth' }));
}

function renderPager() {
  const pager = $('pager');
  pager.replaceChildren();
  if (state.total === 0) {
    pager.hidden = true;
    return;
  }
  pager.hidden = false;
  const pages = totalPages();
  const cur = state.page;
  const pageBtn = (label, page, opts = {}) => {
    const btn = el('button', 'pager-btn' + (opts.current ? ' current' : ''), label);
    btn.type = 'button';
    btn.disabled = Boolean(opts.disabled);
    if (opts.current) btn.setAttribute('aria-current', 'page');
    if (opts.aria) btn.setAttribute('aria-label', opts.aria);
    btn.addEventListener('click', () => goToPage(page));
    return btn;
  };
  pager.appendChild(pageBtn('‹', cur - 1, { disabled: cur <= 1, aria: '上一页' }));
  const nums = [...new Set([1, pages, cur - 1, cur, cur + 1])]
    .filter((n) => n >= 1 && n <= pages)
    .sort((a, b) => a - b);
  let prev = 0;
  for (const n of nums) {
    if (prev && n - prev > 1) pager.appendChild(el('span', 'pager-ellipsis', '…'));
    pager.appendChild(pageBtn(String(n), n, { current: n === cur }));
    prev = n;
  }
  pager.appendChild(pageBtn('›', cur + 1, { disabled: cur >= pages, aria: '下一页' }));

  const sizeWrap = el('label', 'page-size');
  sizeWrap.appendChild(document.createTextNode('每页 '));
  const sizeSelect = document.createElement('select');
  for (const size of [12, 24, 48, 96]) {
    const opt = el('option', null, String(size));
    opt.value = String(size);
    sizeSelect.appendChild(opt);
  }
  sizeSelect.value = String(state.pageSize);
  sizeSelect.setAttribute('aria-label', '每页条数');
  sizeSelect.addEventListener('change', () => {
    const firstVisible = (state.page - 1) * state.pageSize;
    state.pageSize = Number(sizeSelect.value);
    localStorage.setItem('mezn-page-size', String(state.pageSize));
    state.page = Math.floor(firstVisible / state.pageSize) + 1;
    loadLinks(false);
  });
  sizeWrap.appendChild(sizeSelect);
  sizeWrap.appendChild(document.createTextNode(' 条'));
  pager.appendChild(sizeWrap);

  if (pages > 7) {
    const jumpWrap = el('span', 'page-jump');
    const jumpInput = document.createElement('input');
    jumpInput.type = 'number';
    jumpInput.min = '1';
    jumpInput.max = String(pages);
    jumpInput.placeholder = '页码';
    jumpInput.setAttribute('aria-label', '跳转到页码');
    const jump = () => {
      const target = Number(jumpInput.value);
      if (target >= 1) goToPage(target);
    };
    jumpInput.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') jump();
    });
    const jumpBtn = el('button', 'pager-btn pager-jump-btn', '跳转');
    jumpBtn.type = 'button';
    jumpBtn.addEventListener('click', jump);
    jumpWrap.append(jumpInput, jumpBtn);
    pager.appendChild(jumpWrap);
  }
}

function renderLinks() {
  const grid = $('grid');
  grid.replaceChildren();
  state.links.forEach((link, index) => grid.appendChild(cardNode(link, index)));
  $('resultCount').textContent = state.total > 0
    ? '共 ' + state.total + ' 条' + (totalPages() > 1
      ? ' · 第 ' + state.page + '/' + totalPages() + ' 页' : '')
    : '';
  renderPager();
  const empty = $('empty');
  if (state.links.length === 0) {
    empty.hidden = false;
    empty.replaceChildren();
    if (state.q || state.tagIds.size > 0) {
      empty.appendChild(el('p', null, '没有匹配的条目，试试拼音搜索（如 gj）或清除标签筛选。'));
    } else {
      empty.appendChild(el('p', null, '还没有收藏任何 URL。'));
      const btn = el('button', 'btn btn-primary', '+ 添加第一个');
      btn.type = 'button';
      btn.addEventListener('click', () => openAdd());
      empty.appendChild(btn);
    }
  } else {
    empty.hidden = true;
  }
  applyView();
}

function cardNode(link, index) {
  const card = el('article', 'card' + (index === state.selected ? ' selected' : ''));
  card.dataset.index = String(index);
  card.title = link.url;

  const head = el('div', 'card-head');
  head.appendChild(iconNode(link.icon_path, link.title, link.host, 'card-icon'));
  const titles = el('div', 'card-titles');
  const titleDiv = el('div', 'card-title');
  if (link.pinned) titleDiv.appendChild(el('span', 'pin-mark', '★ '));
  titleDiv.appendChild(document.createTextNode(link.title || link.host));
  titles.appendChild(titleDiv);
  titles.appendChild(el('div', 'card-host', link.host));
  head.appendChild(titles);
  const detailBtn = el('button', 'icon-btn', 'ⓘ');
  detailBtn.type = 'button';
  detailBtn.title = '详情';
  detailBtn.setAttribute('aria-label', '详情');
  detailBtn.addEventListener('click', (e) => { e.stopPropagation(); openDetail(link); });
  head.appendChild(detailBtn);
  card.appendChild(head);

  if (link.description) card.appendChild(el('div', 'card-desc', link.description));
  if (link.note) {
    const note = el('div', 'card-note', link.note.split('\n')[0]);
    note.title = link.note;
    card.appendChild(note);
  }
  if (link.tags.length > 0) {
    const tagsRow = el('div', 'card-tags');
    for (const tag of link.tags) {
      const chip = el('button', 'tag-chip', '#' + tag.name);
      chip.type = 'button';
      chip.addEventListener('click', (e) => {
        e.stopPropagation();
        toggleTagFilter(tag.id);
      });
      tagsRow.appendChild(chip);
    }
    card.appendChild(tagsRow);
  }

  card.addEventListener('click', () => openLink(link));
  return card;
}

function openLink(link) {
  const payload = JSON.stringify({});
  if (navigator.sendBeacon) {
    navigator.sendBeacon('/api/links/' + link.id + '/visit',
      new Blob([payload], { type: 'application/json' }));
  } else {
    fetch('/api/links/' + link.id + '/visit', {
      method: 'POST', keepalive: true,
      headers: { 'x-mezn-request': '1', 'content-type': 'application/json' },
      body: payload,
    }).catch(() => {});
  }
  window.open(link.url, '_blank', 'noopener,noreferrer');
  link.click_count += 1;
  link.last_opened_at = Math.floor(Date.now() / 1000);
}

async function togglePin(link) {
  try {
    const data = await api('/api/links/' + link.id, {
      method: 'PUT',
      body: JSON.stringify(linkToPayload(link, { pinned: !link.pinned })),
    });
    Object.assign(link, data.link);
    await loadLinks(false);
  } catch (err) {
    toast(err.message, true);
  }
}

function linkToPayload(link, overrides = {}) {
  return {
    url: link.url,
    title: link.title,
    description: link.description,
    note: link.note,
    icon_path: link.icon_path,
    title_source: link.title_source,
    description_source: link.description_source,
    icon_source: link.icon_source,
    pinned: link.pinned,
    tags: link.tags.map((t) => t.name),
    ...overrides,
  };
}

const SOURCE_NAMES = { title: '标题', description: '描述', icon: '图标' };

async function refreshLink(link) {
  try {
    toast('正在重新抓取…');
    const data = await api('/api/links/' + link.id + '/refresh', {
      method: 'POST', body: JSON.stringify({}),
    });
    Object.assign(link, data.link);
    renderLinks();
    const preserved = (data.preserved_manual || [])
      .map((f) => SOURCE_NAMES[f]).filter(Boolean);
    toast(preserved.length > 0
      ? '已更新自动字段；手动修改的' + preserved.join('、') + '保持不变'
      : '已重新抓取');
    return data.link;
  } catch (err) {
    toast('抓取失败：' + err.message, true);
    return null;
  }
}

// ---------- modals ----------

function showModal(id) { $(id).hidden = false; }
function hideModal(id) { $(id).hidden = true; }
function anyModalOpen() {
  return [...document.querySelectorAll('.modal-overlay')].some((m) => !m.hidden);
}
function closeTopModal() {
  const open = [...document.querySelectorAll('.modal-overlay')].filter((m) => !m.hidden);
  if (open.length > 0) open[open.length - 1].hidden = true;
}

// ---------- add / edit form ----------

const form = {
  editingId: null,
  sources: { title: 'auto', description: 'auto', icon: 'auto' },
  autoValues: { title: '', description: '', icon_path: null },
  iconPath: null,
  tags: [],
  lastFetchedUrl: '',
  fetchSeq: 0,
  composing: false,
  suggestIndex: -1,
};

function updateSourceBadges() {
  $('titleSourceBadge').hidden = form.sources.title !== 'manual';
  $('restoreTitle').hidden = form.sources.title !== 'manual';
  $('descSourceBadge').hidden = form.sources.description !== 'manual';
  $('restoreDesc').hidden = form.sources.description !== 'manual';
  $('iconSourceBadge').hidden = form.sources.icon !== 'manual';
}

function renderIconPreview() {
  const preview = $('iconPreview');
  preview.replaceChildren();
  preview.style.background = '';
  let host = '';
  try { host = new URL($('fUrl').value.trim()).hostname; } catch { /* not yet */ }
  const node = iconNode(form.iconPath, $('fTitle').value, host, '');
  preview.style.background = node.style.background;
  preview.textContent = node.textContent;
  for (const child of [...node.childNodes]) preview.appendChild(child);
}

function resetForm() {
  form.editingId = null;
  form.sources = { title: 'auto', description: 'auto', icon: 'auto' };
  form.autoValues = { title: '', description: '', icon_path: null };
  form.iconPath = null;
  form.tags = [];
  form.lastFetchedUrl = '';
  form.fetchSeq += 1;
  $('editForm').reset();
  $('fetchStatus').textContent = '';
  $('deleteBtn').hidden = true;
  renderTagChips();
  updateSourceBadges();
  renderIconPreview();
}

function openAdd(prefill = {}) {
  resetForm();
  $('editTitle').textContent = '添加 URL';
  if (prefill.url) $('fUrl').value = prefill.url;
  if (prefill.title) {
    $('fTitle').value = prefill.title;
    form.autoValues.title = prefill.title;
  }
  renderIconPreview();
  showModal('editModal');
  setTimeout(() => $(prefill.url ? 'fTagInput' : 'fUrl').focus(), 50);
  if (prefill.url) fetchForForm();
}

function openEdit(link) {
  resetForm();
  form.editingId = link.id;
  form.sources = {
    title: link.title_source,
    description: link.description_source,
    icon: link.icon_source,
  };
  form.autoValues = {
    title: link.title_source === 'auto' ? link.title : '',
    description: link.description_source === 'auto' ? link.description : '',
    icon_path: link.icon_source === 'auto' ? link.icon_path : null,
  };
  form.iconPath = link.icon_path;
  form.tags = link.tags.map((t) => t.name);
  form.lastFetchedUrl = link.url;
  $('editTitle').textContent = '编辑 URL';
  $('fUrl').value = link.url;
  $('fTitle').value = link.title;
  $('fDesc').value = link.description;
  $('fNote').value = link.note;
  $('fPinned').checked = link.pinned;
  $('deleteBtn').hidden = false;
  renderTagChips();
  updateSourceBadges();
  renderIconPreview();
  showModal('editModal');
  setTimeout(() => $('fTitle').focus(), 50);
}

async function fetchForForm(restoreField = null) {
  const url = $('fUrl').value.trim();
  if (!/^https?:\/\//i.test(url)) {
    if (restoreField) toast('先填写有效的 http/https URL', true);
    return;
  }
  const seq = ++form.fetchSeq;
  form.lastFetchedUrl = url;
  $('fetchStatus').textContent = '正在抓取标题、描述与图标…';
  $('fetchBtn').disabled = true;
  try {
    const data = await api('/api/metadata', {
      method: 'POST', body: JSON.stringify({ url }),
    });
    if (seq !== form.fetchSeq) return; // stale response
    if (restoreField) form.sources[restoreField] = 'auto';
    if (form.sources.title === 'auto' && data.title) {
      $('fTitle').value = data.title;
      form.autoValues.title = data.title;
    }
    if (form.sources.description === 'auto' && data.description) {
      $('fDesc').value = data.description;
      form.autoValues.description = data.description;
    }
    if (form.sources.icon === 'auto' && data.icon_path) {
      form.iconPath = data.icon_path;
      form.autoValues.icon_path = data.icon_path;
    }
    const got = [];
    if (data.title) got.push('标题');
    if (data.description) got.push('描述');
    if (data.icon_path) got.push('图标');
    $('fetchStatus').textContent = got.length > 0
      ? '已自动获取' + got.join('、') + '，手动改过的字段不会被覆盖。'
      : '站点没有提供可抓取的信息，请手动填写（图标可用首字母头像或自行上传）。';
    updateSourceBadges();
    renderIconPreview();
  } catch (err) {
    if (seq !== form.fetchSeq) return;
    $('fetchStatus').textContent = '抓取失败：' + err.message + '。可以手动填写，图标可自行上传。';
  } finally {
    if (seq === form.fetchSeq) $('fetchBtn').disabled = false;
  }
}

const debouncedFetch = debounce(() => {
  const url = $('fUrl').value.trim();
  if (url && url !== form.lastFetchedUrl && /^https?:\/\/[^/]+\.[^/]+/i.test(url)) {
    fetchForForm();
  }
}, 700);

function renderTagChips() {
  const wrap = $('tagChips');
  wrap.replaceChildren();
  form.tags.forEach((name, i) => {
    const chip = el('span', 'edit-chip');
    chip.appendChild(document.createTextNode(name));
    const remove = el('button', null, '✕');
    remove.type = 'button';
    remove.setAttribute('aria-label', '移除标签 ' + name);
    remove.addEventListener('click', () => {
      form.tags.splice(i, 1);
      renderTagChips();
      $('fTagInput').focus();
    });
    chip.appendChild(remove);
    wrap.appendChild(chip);
  });
}

function commitTag(raw) {
  const name = (raw || '').trim().replace(/^#+/, '').trim();
  if (!name) return false;
  if (!form.tags.some((t) => t.toLowerCase() === name.toLowerCase())) {
    form.tags.push(name);
    renderTagChips();
  }
  $('fTagInput').value = '';
  hideSuggest();
  return true;
}

function hideSuggest() {
  $('tagSuggest').hidden = true;
  form.suggestIndex = -1;
}

function renderSuggest() {
  const query = $('fTagInput').value.trim().toLowerCase();
  const box = $('tagSuggest');
  box.replaceChildren();
  if (!query) { hideSuggest(); return; }
  const chosen = new Set(form.tags.map((t) => t.toLowerCase()));
  const matches = state.tags
    .filter((t) => !chosen.has(t.name.toLowerCase()))
    .filter((t) => t.name.toLowerCase().includes(query)
      || t.pinyin.includes(query) || t.initials.includes(query))
    .slice(0, 8);
  const exact = state.tags.some((t) => t.name.toLowerCase() === query);
  const items = matches.map((t) => ({ name: t.name, count: t.count }));
  if (!exact && !chosen.has(query)) {
    items.push({ name: $('fTagInput').value.trim(), count: null, create: true });
  }
  if (items.length === 0) { hideSuggest(); return; }
  items.forEach((item, i) => {
    const btn = el('button', i === form.suggestIndex ? 'active' : '');
    btn.type = 'button';
    btn.appendChild(el('span', null,
      (item.create ? '新建标签「' + item.name + '」' : item.name)));
    btn.appendChild(el('span', 'count',
      item.count === null ? '' : item.count + ' 条'));
    btn.addEventListener('mousedown', (e) => {
      e.preventDefault();
      commitTag(item.name);
      $('fTagInput').focus();
    });
    box.appendChild(btn);
  });
  box.hidden = false;
  box.dataset.count = String(items.length);
}

async function saveForm(event) {
  event.preventDefault();
  commitTag($('fTagInput').value);
  const payload = {
    url: $('fUrl').value.trim(),
    title: $('fTitle').value.trim(),
    description: $('fDesc').value.trim(),
    note: $('fNote').value,
    icon_path: form.iconPath,
    title_source: form.sources.title,
    description_source: form.sources.description,
    icon_source: form.sources.icon,
    pinned: $('fPinned').checked,
    tags: form.tags,
  };
  if (!payload.url) {
    toast('URL 不能为空', true);
    $('fUrl').focus();
    return;
  }
  $('saveBtn').disabled = true;
  try {
    if (form.editingId) {
      await api('/api/links/' + form.editingId, {
        method: 'PUT', body: JSON.stringify(payload),
      });
      toast('已保存');
    } else {
      await api('/api/links', { method: 'POST', body: JSON.stringify(payload) });
      toast('已添加');
    }
    hideModal('editModal');
    await loadTags();
    await loadLinks(!form.editingId);
  } catch (err) {
    if (err.status === 409 && err.data && err.data.existing) {
      const existing = err.data.existing;
      toast('该 URL 已存在：' + (existing.title || existing.host), true, '查看已有', () => {
        hideModal('editModal');
        openDetail(existing);
      });
    } else {
      toast(err.message, true);
    }
  } finally {
    $('saveBtn').disabled = false;
  }
}

// ---------- detail ----------

function openDetail(link) {
  const body = $('detailBody');
  body.replaceChildren();

  const head = el('div', 'detail-head');
  head.appendChild(iconNode(link.icon_path, link.title, link.host, 'icon-preview'));
  const titles = el('div');
  titles.appendChild(el('div', 'detail-title', link.title || link.host));
  const urlLink = el('a', 'detail-url', link.url);
  urlLink.href = link.url;
  urlLink.target = '_blank';
  urlLink.rel = 'noopener noreferrer';
  titles.appendChild(urlLink);
  head.appendChild(titles);
  body.appendChild(head);

  if (link.description) {
    const section = el('div', 'detail-section');
    section.appendChild(el('h3', null, '描述'));
    section.appendChild(el('div', null, link.description));
    body.appendChild(section);
  }
  if (link.note) {
    const section = el('div', 'detail-section');
    section.appendChild(el('h3', null, '备注 Note'));
    section.appendChild(el('div', 'detail-note', link.note));
    body.appendChild(section);
  }
  if (link.tags.length > 0) {
    const section = el('div', 'detail-section');
    section.appendChild(el('h3', null, '标签'));
    const row = el('div', 'card-tags');
    for (const tag of link.tags) {
      const chip = el('button', 'tag-chip', '#' + tag.name + '（' + tag.group + ' 组）');
      chip.type = 'button';
      chip.addEventListener('click', () => {
        hideModal('detailModal');
        if (!state.tagIds.has(tag.id)) toggleTagFilter(tag.id);
      });
      row.appendChild(chip);
    }
    section.appendChild(row);
    body.appendChild(section);
  }

  const sourceText = (s) => (s === 'manual' ? '手动' : '自动');
  const meta = el('div', 'detail-meta');
  meta.appendChild(el('span', null,
    '标题来源：' + sourceText(link.title_source)
    + ' · 描述来源：' + sourceText(link.description_source)
    + ' · 图标来源：' + sourceText(link.icon_source)));
  meta.appendChild(el('span', null,
    '添加于 ' + fmtDate(link.created_at) + ' · 更新于 ' + fmtDate(link.updated_at)));
  meta.appendChild(el('span', null,
    '打开 ' + link.click_count + ' 次'
    + (link.last_opened_at ? ' · 最近打开 ' + fmtDate(link.last_opened_at) : '')));
  body.appendChild(meta);

  const actions = el('div', 'detail-actions');
  const openBtn = el('button', 'btn btn-primary', '打开');
  openBtn.type = 'button';
  openBtn.addEventListener('click', () => openLink(link));
  const pinBtn = el('button', 'btn', link.pinned ? '取消置顶' : '置顶');
  pinBtn.type = 'button';
  pinBtn.addEventListener('click', async () => {
    await togglePin(link);
    openDetail(link);
  });
  const editBtn = el('button', 'btn', '编辑');
  editBtn.type = 'button';
  editBtn.addEventListener('click', () => { hideModal('detailModal'); openEdit(link); });
  const refreshBtn = el('button', 'btn', '重新抓取');
  refreshBtn.type = 'button';
  refreshBtn.addEventListener('click', async () => {
    const updated = await refreshLink(link);
    if (updated) openDetail(updated);
  });
  const deleteBtn = el('button', 'btn btn-danger', '删除');
  deleteBtn.type = 'button';
  deleteBtn.addEventListener('click', async () => {
    if (!confirm('删除「' + (link.title || link.host) + '」？')) return;
    try {
      await api('/api/links/' + link.id, { method: 'DELETE' });
      hideModal('detailModal');
      toast('已删除');
      await loadTags();
      await loadLinks(false);
    } catch (err) {
      toast(err.message, true);
    }
  });
  actions.append(openBtn, pinBtn, editBtn, refreshBtn, deleteBtn);
  body.appendChild(actions);
  showModal('detailModal');
}

// ---------- batch add ----------

async function runBatch() {
  const urls = $('batchUrls').value.split('\n').map((s) => s.trim()).filter(Boolean);
  const sharedTags = $('batchTags').value.split(/[\s,，、]+/).filter(Boolean);
  if (urls.length === 0) {
    toast('先粘贴至少一个 URL', true);
    return;
  }
  const result = $('batchResult');
  result.replaceChildren();
  $('batchStart').disabled = true;
  let ok = 0;
  let skipped = 0;
  let failed = 0;
  for (const url of urls) {
    const row = el('div', null, '处理中：' + url);
    result.appendChild(row);
    row.scrollIntoView({ block: 'nearest' });
    let meta = {};
    try {
      meta = await api('/api/metadata', {
        method: 'POST', body: JSON.stringify({ url }),
      });
    } catch { /* fall through: create with empty metadata */ }
    try {
      const data = await api('/api/links', {
        method: 'POST',
        body: JSON.stringify({
          url,
          title: meta.title || '',
          description: meta.description || '',
          note: '',
          icon_path: meta.icon_path || null,
          title_source: 'auto',
          description_source: 'auto',
          icon_source: 'auto',
          pinned: false,
          tags: sharedTags,
        }),
      });
      ok += 1;
      row.className = 'ok';
      row.textContent = '✓ ' + (data.link.title || url);
    } catch (err) {
      if (err.status === 409) {
        skipped += 1;
        row.className = 'skip';
        row.textContent = '跳过（已存在）：' + url;
      } else {
        failed += 1;
        row.className = 'err';
        row.textContent = '✗ ' + url + '：' + err.message;
      }
    }
  }
  $('batchStart').disabled = false;
  toast('批量添加完成：成功 ' + ok + '，跳过 ' + skipped + '，失败 ' + failed,
    failed > 0);
  await loadTags();
  await loadLinks(true);
}

// ---------- tag management ----------

function renderTagManage() {
  const list = $('tagManageList');
  list.replaceChildren();
  if (state.tags.length === 0) {
    list.appendChild(el('p', 'hint', '还没有标签。'));
    return;
  }
  for (const tag of state.tags) {
    const row = el('div', 'tag-manage-row');
    const nameInput = document.createElement('input');
    nameInput.type = 'text';
    nameInput.value = tag.name;
    nameInput.setAttribute('aria-label', '标签名');
    const groupSelect = document.createElement('select');
    groupSelect.setAttribute('aria-label', '分组字母');
    const autoOption = el('option', null, '自动（' + tag.group_key + '）');
    autoOption.value = '';
    groupSelect.appendChild(autoOption);
    for (const g of ['@', ...'ABCDEFGHIJKLMNOPQRSTUVWXYZ', '#']) {
      const option = el('option', null, g + ' 组');
      option.value = g;
      groupSelect.appendChild(option);
    }
    groupSelect.value = tag.group_override || '';
    const count = el('span', 'count', tag.count + ' 条');
    const saveBtn = el('button', 'btn btn-ghost btn-small', '保存');
    saveBtn.type = 'button';
    saveBtn.addEventListener('click', async () => {
      try {
        await api('/api/tags/' + tag.id, {
          method: 'PUT',
          body: JSON.stringify({
            name: nameInput.value.trim(),
            group_override: groupSelect.value || null,
          }),
        });
        toast('标签已更新');
        await loadTags();
        await loadLinks(false);
        renderTagManage();
      } catch (err) {
        toast(err.message, true);
      }
    });
    const deleteBtn = el('button', 'btn btn-danger btn-small', '删除');
    deleteBtn.type = 'button';
    deleteBtn.addEventListener('click', async () => {
      if (!confirm('删除标签「' + tag.name + '」？条目本身不会被删除。')) return;
      try {
        await api('/api/tags/' + tag.id, { method: 'DELETE' });
        toast('标签已删除');
        await loadTags();
        await loadLinks(false);
        renderTagManage();
      } catch (err) {
        toast(err.message, true);
      }
    });
    row.append(nameInput, groupSelect, count, saveBtn, deleteBtn);
    list.appendChild(row);
  }
}

// ---------- export / import ----------

async function exportJson() {
  try {
    const resp = await fetch('/api/export', { headers: { 'x-mezn-request': '1' } });
    if (!resp.ok) throw new Error('导出失败 HTTP ' + resp.status);
    const blob = await resp.blob();
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = 'mezn-url-export.json';
    a.click();
    URL.revokeObjectURL(a.href);
    toast('已导出');
  } catch (err) {
    toast(err.message, true);
  }
}

async function importJson(file) {
  try {
    const text = await file.text();
    const parsed = JSON.parse(text);
    const links = Array.isArray(parsed) ? parsed : parsed.links;
    if (!Array.isArray(links)) throw new Error('文件格式不对：缺少 links 数组');
    const data = await api('/api/import', {
      method: 'POST', body: JSON.stringify({ links }),
    });
    toast('导入完成：新增 ' + data.imported + '，跳过 ' + data.skipped
      + (data.errors && data.errors.length ? '（' + data.errors[0] + '）' : ''),
      data.errors && data.errors.length > 0);
    await loadTags();
    await loadLinks(true);
  } catch (err) {
    toast('导入失败：' + err.message, true);
  }
}

// ---------- keyboard ----------

function gridColumns() {
  const cards = $('grid').children;
  if (cards.length === 0) return 1;
  const firstTop = cards[0].offsetTop;
  let cols = 0;
  for (const card of cards) {
    if (card.offsetTop !== firstTop) break;
    cols += 1;
  }
  return Math.max(1, cols);
}

function selectCard(index) {
  if (state.links.length === 0) return;
  state.selected = Math.max(0, Math.min(index, state.links.length - 1));
  [...$('grid').children].forEach((card, i) => {
    card.classList.toggle('selected', i === state.selected);
  });
  const card = $('grid').children[state.selected];
  if (card) card.scrollIntoView({ block: 'nearest' });
}

document.addEventListener('keydown', (event) => {
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
    event.preventDefault();
    openSearch();
    return;
  }
  if (event.key === 'Escape') {
    if (!$('searchOverlay').hidden) closeSearch();
    else if (anyModalOpen()) closeTopModal();
    else closeDrawer();
    return;
  }
  const target = event.target;
  const typing = target instanceof HTMLInputElement
    || target instanceof HTMLTextAreaElement
    || target instanceof HTMLSelectElement
    || target.isContentEditable;
  if (typing || anyModalOpen()) return;
  if (event.key === '/') {
    event.preventDefault();
    openSearch();
  } else if (event.key === 'n' && !event.ctrlKey && !event.metaKey) {
    event.preventDefault();
    openAdd();
  } else if (event.key.startsWith('Arrow')) {
    event.preventDefault();
    const cols = gridColumns();
    const current = state.selected < 0 ? 0 : state.selected;
    const delta = {
      ArrowRight: 1, ArrowLeft: -1, ArrowDown: cols, ArrowUp: -cols,
    }[event.key];
    selectCard(state.selected < 0 ? 0 : current + delta);
  } else if (event.key === 'PageDown') {
    event.preventDefault();
    goToPage(state.page + 1);
  } else if (event.key === 'PageUp') {
    event.preventDefault();
    goToPage(state.page - 1);
  } else if (event.key === 'Enter' && state.selected >= 0) {
    event.preventDefault();
    openLink(state.links[state.selected]);
  }
});

// ---------- drawer (mobile tags) ----------

function openDrawer() {
  $('tagPanel').classList.add('open');
  $('drawerOverlay').hidden = false;
}
function closeDrawer() {
  $('tagPanel').classList.remove('open');
  $('drawerOverlay').hidden = true;
}

// ---------- wiring ----------

function init() {
  initTheme();
  applyView();
  window.addEventListener('resize', applyView);
  $('sortSelect').value = state.sort;

  const bookmarklet = "javascript:window.open('"
    + window.location.origin
    + "/add?url='+encodeURIComponent(location.href)"
    + "+'&title='+encodeURIComponent(document.title),'_blank','width=660,height=780')";
  $('bookmarkletLink').href = bookmarklet;

  const onSearch = debounce(() => {
    state.q = $('search').value.trim();
    renderActiveFilters();
    loadLinks(true);
  }, 180);
  $('search').addEventListener('input', onSearch);
  $('search').addEventListener('keydown', (event) => {
    if (event.key === 'Enter') {
      event.preventDefault();
      const link = state.links[state.selected >= 0 ? state.selected : 0];
      if (link) { closeSearch(); openLink(link); }
    } else if (event.key === 'ArrowDown') {
      event.preventDefault();
      closeSearch();
      selectCard(0);
    }
  });

  $('sortSelect').addEventListener('change', () => {
    state.sort = $('sortSelect').value;
    localStorage.setItem('mezn-sort', state.sort);
    loadLinks(true);
  });
  $('viewGrid').addEventListener('click', () => {
    state.view = 'grid';
    localStorage.setItem('mezn-view', state.view);
    applyView();
  });
  $('viewList').addEventListener('click', () => {
    state.view = 'list';
    localStorage.setItem('mezn-view', state.view);
    applyView();
  });
  $('clearTags').addEventListener('click', () => {
    state.tagIds.clear();
    renderTags();
    loadLinks(true);
  });
  $('railHome').addEventListener('click', () => {
    $('search').value = '';
    state.q = '';
    state.tagIds.clear();
    renderTags();
    loadLinks(true);
    window.scrollTo({ top: 0, behavior: 'smooth' });
  });
  $('railSearch').addEventListener('click', openSearch);
  $('searchClose').addEventListener('click', closeSearch);
  $('searchOverlay').addEventListener('click', (e) => {
    if (e.target === $('searchOverlay')) closeSearch();
  });
  $('railAdd').addEventListener('click', () => openAdd());
  $('railTags').addEventListener('click', openDrawer);
  $('closeTags').addEventListener('click', closeDrawer);
  $('drawerOverlay').addEventListener('click', closeDrawer);

  const menu = $('menu');
  $('menuBtn').addEventListener('click', (e) => {
    e.stopPropagation();
    menu.hidden = !menu.hidden;
  });
  document.addEventListener('click', (e) => {
    if (!menu.hidden && !menu.contains(e.target)) menu.hidden = true;
  });
  menu.addEventListener('click', (e) => {
    const action = e.target.dataset && e.target.dataset.action;
    if (!action) return;
    menu.hidden = true;
    if (action === 'batch') showModal('batchModal');
    else if (action === 'tags') { renderTagManage(); showModal('tagsModal'); }
    else if (action === 'export') exportJson();
    else if (action === 'import') $('importFile').click();
    else if (action === 'bookmarklet') showModal('helpModal');
    else if (action === 'theme') toggleTheme();
  });
  $('importFile').addEventListener('change', () => {
    const file = $('importFile').files[0];
    if (file) importJson(file);
    $('importFile').value = '';
  });

  for (const overlay of document.querySelectorAll('.modal-overlay')) {
    overlay.addEventListener('click', (e) => {
      if (e.target === overlay) overlay.hidden = true;
    });
    for (const btn of overlay.querySelectorAll('[data-close]')) {
      btn.addEventListener('click', () => { overlay.hidden = true; });
    }
  }

  // Edit form wiring.
  $('editForm').addEventListener('submit', saveForm);
  $('fUrl').addEventListener('input', debouncedFetch);
  $('fUrl').addEventListener('blur', () => {
    const url = $('fUrl').value.trim();
    if (url && url !== form.lastFetchedUrl) fetchForForm();
  });
  $('fetchBtn').addEventListener('click', () => fetchForForm());
  $('fTitle').addEventListener('input', () => {
    form.sources.title = $('fTitle').value === form.autoValues.title && form.autoValues.title
      ? 'auto' : 'manual';
    updateSourceBadges();
    renderIconPreview();
  });
  $('fDesc').addEventListener('input', () => {
    form.sources.description =
      $('fDesc').value === form.autoValues.description && form.autoValues.description
        ? 'auto' : 'manual';
    updateSourceBadges();
  });
  $('restoreTitle').addEventListener('click', () => fetchForForm('title'));
  $('restoreDesc').addEventListener('click', () => fetchForForm('description'));
  $('uploadIconBtn').addEventListener('click', () => $('iconFile').click());
  $('iconFile').addEventListener('change', async () => {
    const file = $('iconFile').files[0];
    $('iconFile').value = '';
    if (!file) return;
    try {
      const data = await api('/api/icons/upload', {
        method: 'POST',
        headers: { 'content-type': file.type || 'application/octet-stream' },
        body: file,
      });
      form.iconPath = data.icon_path;
      form.sources.icon = 'manual';
      updateSourceBadges();
      renderIconPreview();
      toast('图标已上传（手动，重新抓取不会覆盖）');
    } catch (err) {
      toast(err.message, true);
    }
  });
  $('resetIconBtn').addEventListener('click', async () => {
    form.sources.icon = 'auto';
    form.iconPath = null;
    updateSourceBadges();
    renderIconPreview();
    await fetchForForm('icon');
  });
  $('deleteBtn').addEventListener('click', async () => {
    if (!form.editingId) return;
    if (!confirm('删除这条 URL？')) return;
    try {
      await api('/api/links/' + form.editingId, { method: 'DELETE' });
      hideModal('editModal');
      toast('已删除');
      await loadTags();
      await loadLinks(false);
    } catch (err) {
      toast(err.message, true);
    }
  });

  // Tag input with IME-safe commit + pinyin suggestions.
  const tagInput = $('fTagInput');
  tagInput.addEventListener('compositionstart', () => { form.composing = true; });
  tagInput.addEventListener('compositionend', () => {
    form.composing = false;
    renderSuggest();
  });
  tagInput.addEventListener('input', () => {
    if (!form.composing) renderSuggest();
  });
  tagInput.addEventListener('blur', () => setTimeout(hideSuggest, 150));
  tagInput.addEventListener('keydown', (event) => {
    if (form.composing || event.isComposing || event.keyCode === 229) return;
    if (event.key === 'Enter' || event.key === ',' || event.key === '，'
      || event.key === '、' || event.key === ' ') {
      if (tagInput.value.trim()) {
        event.preventDefault();
        const suggestBox = $('tagSuggest');
        if (event.key === 'Enter' && form.suggestIndex >= 0
          && suggestBox.children[form.suggestIndex]) {
          suggestBox.children[form.suggestIndex]
            .dispatchEvent(new MouseEvent('mousedown'));
        } else {
          commitTag(tagInput.value);
        }
      } else if (event.key === 'Enter') {
        event.preventDefault(); // don't submit the form from the tag box
      }
    } else if (event.key === 'Backspace' && !tagInput.value && form.tags.length > 0) {
      form.tags.pop();
      renderTagChips();
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      const count = Number($('tagSuggest').dataset.count || 0);
      if (count > 0) {
        event.preventDefault();
        form.suggestIndex = event.key === 'ArrowDown'
          ? Math.min(form.suggestIndex + 1, count - 1)
          : Math.max(form.suggestIndex - 1, -1);
        renderSuggest();
      }
    } else if (event.key === 'Escape') {
      hideSuggest();
    }
  });
  $('tagInputBox').addEventListener('click', () => tagInput.focus());

  $('batchStart').addEventListener('click', runBatch);

  // Bookmarklet entry: /add?url=...&title=...
  const params = new URLSearchParams(window.location.search);
  loadTags()
    .then(() => loadLinks(true))
    .then(() => {
      if (window.location.pathname === '/add' && params.get('url')) {
        openAdd({ url: params.get('url'), title: params.get('title') || '' });
        window.history.replaceState(null, '', '/');
      }
    })
    .catch((err) => toast('加载失败：' + err.message, true));
}

document.addEventListener('DOMContentLoaded', init);
