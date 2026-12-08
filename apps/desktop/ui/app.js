const tauri = window.__TAURI__;
const invoke = tauri?.core?.invoke;
const listen = tauri?.event?.listen;

const state = {
  user: null,
  guilds: [],
  guild: null,
  view: "home",
  channels: [],
  dms: [],
  users: [],
  channel: null,
  channelTitle: "",
  messages: [],
  hasMore: false,
  voiceChannel: null,
  sharing: false,
  mic: true,
  deafened: false,
  voiceOccupancy: [],
  voiceSince: null,
  voiceTimer: null,
  picking: false,
  members: [],
  serverBase: "",
  panelHidden: null,
  pendingAvatar: null,
  pendingBanner: null,
  userIndex: new Map(),
};

const byId = (id) => document.getElementById(id);

function reportError(message) {
  console.error("[kithos]", message);
}

function showError(message) {
  const node = byId("auth-error");
  node.textContent = message;
  node.hidden = !message;
}

function setAuthMode(mode) {
  const registering = mode === "register";
  byId("display-row").hidden = !registering;
  byId("display_name").hidden = !registering;
  byId("invite-row").hidden = !registering;
  byId("invite").hidden = !registering;
  byId("submit").textContent = registering ? "Create account" : "Sign in";
  byId("toggle").textContent = registering ? "Back to sign in" : "Create account";
  byId("auth-hint").textContent = registering
    ? "Create the first account on this server."
    : "Sign in to your server.";
  byId("auth-hint").dataset.mode = mode;
  showError("");
}

function authMode() {
  return byId("auth-hint").dataset.mode === "register" ? "register" : "login";
}

async function authenticate() {
  const server = byId("server").value.trim();
  const username = byId("username").value.trim();
  const password = byId("password").value;
  const displayName = byId("display_name").value.trim();

  if (!server || !username || !password) {
    showError("Server, username and password are required.");
    return;
  }

  try {
    await invoke("configure", { base: server });
    const user =
      authMode() === "register"
        ? await invoke("register", {
            username,
            displayName,
            password,
            invite: byId("invite").value.trim() || null,
          })
        : await invoke("login", { username, password });
    await enterApp(user);
  } catch (error) {
    showError(String(error));
  }
}

function mediaUrl(path) {
  if (!path) {
    return null;
  }
  return path.startsWith("/") ? `${state.serverBase}${path}` : path;
}

function avatarHtml(node, user) {
  node.textContent = "";
  const url = mediaUrl(user && user.avatar_url);
  if (url) {
    const img = document.createElement("img");
    img.src = url;
    img.alt = "";
    node.append(img);
    return;
  }
  node.textContent = initials((user && (user.display_name || user.username)) || "?");
}

function avatarEl(user, className) {
  const node = document.createElement("span");
  node.className = className || "avatar";
  avatarHtml(node, user);
  return node;
}

function rebuildUserIndex() {
  state.userIndex = new Map();
  if (state.user) {
    state.userIndex.set(state.user.id, state.user);
  }
  for (const user of state.users) {
    state.userIndex.set(user.id, user);
  }
  for (const member of state.members) {
    state.userIndex.set(member.user.id, member.user);
  }
  for (const dm of state.dms) {
    state.userIndex.set(dm.user.id, dm.user);
  }
}

function applyPanelVisibility() {
  const app = byId("app");
  const hidden =
    state.panelHidden === null ? app.clientWidth < 1200 : !state.panelHidden;
  app.classList.toggle("panel-hidden", hidden);
}

function openProfile(user) {
  if (!user) {
    return;
  }

  byId("profile-display").textContent = user.display_name || user.username;
  byId("profile-username").textContent = `@${user.username}`;
  byId("profile-bio").textContent = user.bio || "";
  avatarHtml(byId("profile-avatar"), user);

  const banner = byId("profile-banner");
  banner.innerHTML = "";
  const bannerUrl = mediaUrl(user.banner_url);
  if (bannerUrl) {
    const img = document.createElement("img");
    img.src = bannerUrl;
    banner.append(img);
  }

  const roles = byId("profile-roles");
  roles.innerHTML = "";
  const member = state.members.find((entry) => entry.user.id === user.id);
  if (member && member.role !== "member") {
    const tag = document.createElement("span");
    tag.className = "role-tag";
    tag.textContent = member.role;
    roles.append(tag);
  }

  byId("profile-overlay").hidden = false;
}

async function enterApp(user) {
  state.user = user;
  byId("auth").hidden = true;
  byId("app").hidden = false;
  byId("account-name").textContent = user.display_name || user.username;
  avatarHtml(byId("user-avatar"), user);
  state.serverBase = await invoke("server_base");
  applyPanelVisibility();

  state.guilds = await invoke("guilds");
  state.dms = await invoke("dms");
  renderRail();
  await showHome();

  await refreshVoiceOccupancy();

  invoke("connect_events").catch(() => reportError("event stream offline"));
}

function initials(name) {
  return name
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0].toUpperCase())
    .join("");
}

function renderRail() {
  const home = byId("home-button");
  home.classList.toggle("active", state.view === "home");

  const rail = byId("rail-guilds");
  rail.innerHTML = "";

  for (const guild of state.guilds) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "rail-button";
    if (state.view === "guild" && state.guild && state.guild.id === guild.id) {
      button.classList.add("active");
    }
    button.title = guild.name;
    button.textContent = initials(guild.name);
    button.addEventListener("click", () => showGuild(guild));
    rail.append(button);
  }
}

async function showHome() {
  state.view = "home";
  state.guild = null;
  byId("sidebar-title").textContent = "Home";
  renderRail();
  await renderSidebar();
  state.channel = null;
  state.channelTitle = "";
  byId("channel-name").textContent = "Home";
  state.messages = [];
  state.hasMore = false;
  renderMessages();
  setMainMode("home");
  await renderHomeUsers();
  await renderMembersPanel();
}

function setMainMode(mode) {
  const home = mode === "home";
  byId("home-users").hidden = !home;
  byId("messages").hidden = home;
  byId("composer").hidden = home;
}

async function renderHomeUsers() {
  const list = byId("home-users");
  list.innerHTML = "";
  state.users = await invoke("users");

  const online = state.users.filter((user) => user.online);
  const heading = document.createElement("h3");
  heading.textContent = online.length ? `Online — ${online.length}` : "Online";
  list.append(heading);

  if (!online.length) {
    const note = document.createElement("p");
    note.className = "empty-note";
    note.textContent = "Nobody else is online right now.";
    list.append(note);
    return;
  }

  for (const user of online) {
    list.append(memberRow(user));
  }
}

function memberRow(user, role) {
  const row = document.createElement("div");
  row.className = "member";
  row.style.cursor = "pointer";

  const dot = document.createElement("span");
  dot.className = user.online ? "dot online" : "dot";

  const label = document.createElement("span");
  label.className = "name";
  label.textContent = user.display_name || user.username;

  row.append(dot, avatarEl(user), label);

  if (role && role !== "member") {
    const tag = document.createElement("span");
    tag.className = "role-tag";
    tag.textContent = role;
    row.append(tag);
  }

  row.addEventListener("click", () => openProfile(user));
  return row;
}

function panelSection(title, rows) {
  const section = document.createElement("section");
  const heading = document.createElement("h3");
  heading.textContent = title;
  section.append(heading);
  for (const row of rows) {
    section.append(row);
  }
  return section;
}

async function renderMembersPanel() {
  const panel = byId("members-panel");
  panel.innerHTML = "";

  if (state.view === "home") {
    const note = document.createElement("p");
    note.className = "empty-note";
    note.textContent = "Activity from voice channels and games will appear here.";
    panel.append(panelSection("Activity", [note]));
    return;
  }

  if (state.view === "guild" && state.guild) {
    state.members = await invoke("guild_members", { guildId: state.guild.id });
    rebuildUserIndex();
    const admins = state.members.filter((member) => member.role === "admin");
    const rest = state.members.filter((member) => member.role !== "admin");

    if (admins.length) {
      panel.append(
        panelSection(
          "Admin",
          admins.map((member) => memberRow(member.user, "admin")),
        ),
      );
    }
    panel.append(
      panelSection(
        "Members",
        rest.map((member) => memberRow(member.user)),
      ),
    );
    return;
  }

  if (state.channel && state.channel.kind === "dm") {
    const dm = state.dms.find((entry) => entry.id === state.channel.id);
    const rows = [memberRow(state.user)];
    if (dm) {
      rows.push(memberRow(dm.user));
    }
    panel.append(panelSection("Members", rows));
  }
}

async function showGuild(guild) {
  state.view = "guild";
  state.guild = guild;
  state.channels = guild.channels;
  state.picking = false;
  byId("sidebar-title").textContent = guild.name;
  renderRail();
  await renderSidebar();
  setMainMode("channel");

  const firstText = state.channels.find((channel) => channel.kind === "text");
  if (firstText) {
    await openChannel(firstText);
  }
}

let sidebarRender = 0;

async function renderSidebar() {
  const token = ++sidebarRender;
  let dms = null;

  if (state.view === "home") {
    dms = await invoke("dms");
    if (token !== sidebarRender) {
      return;
    }
    state.dms = dms;
  }

  const body = byId("sidebar-body");
  body.innerHTML = "";
  rebuildUserIndex();

  if (state.view === "home") {
    for (const dm of state.dms) {
      body.append(dmRow(dm));
    }

    const add = document.createElement("button");
    add.type = "button";
    add.className = "channel add";
    add.textContent = "+ New message";
    add.addEventListener("click", togglePicker);
    body.append(add);

    if (state.picking) {
      const list = document.createElement("div");
      list.className = "picker";
      for (const user of state.users) {
        const row = document.createElement("button");
        row.type = "button";
        row.className = "channel";
        row.textContent = user.display_name;
        row.addEventListener("click", () => startDm(user));
        list.append(row);
      }
      body.append(list);
    }
    return;
  }

  for (const channel of state.channels) {
    const active =
      (state.channel && state.channel.id === channel.id) || state.voiceChannel === channel.id;
    const row = sidebarRow(channel.name, channel.kind === "voice" ? "\u25B6" : "#", active, () => {
      if (channel.kind === "text") {
        openChannel(channel);
      } else {
        toggleVoice(channel);
      }
    });
    body.append(row);

    if (channel.kind === "voice") {
      const occupied = state.voiceOccupancy.find((entry) => entry.channel_id === channel.id);
      for (const user of occupied ? occupied.users : []) {
        const entry = voiceMemberRow(user);
        entry.classList.add("in-voice");
        body.append(entry);
      }
    }
  }
}

function dmRow(dm) {
  const row = document.createElement("div");
  row.className = "channel dm-row";
  row.tabIndex = 0;
  row.setAttribute("role", "button");
  if (state.channel && state.channel.id === dm.id) {
    row.classList.add("active");
  }

  row.append(avatarEl(dm.user));
  const text = document.createElement("span");
  text.className = "dm-name";
  text.textContent = dm.user.display_name || dm.user.username;
  row.append(text);

  const remove = document.createElement("button");
  remove.type = "button";
  remove.className = "dm-remove";
  remove.title = "Remove conversation";
  remove.textContent = "\u00D7";
  remove.addEventListener("click", async (event) => {
    event.stopPropagation();
    await invoke("hide_dm", { channelId: dm.id });
    if (state.channel && state.channel.id === dm.id) {
      state.channel = null;
      state.messages = [];
      byId("channel-name").textContent = "Home";
      renderMessages();
    }
    await renderSidebar();
  });
  row.append(remove);

  row.addEventListener("click", () => openDm(dm));
  row.addEventListener("keydown", (event) => {
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      openDm(dm);
    }
  });
  row.addEventListener("contextmenu", (event) => {
    event.preventDefault();
    openProfile(dm.user);
  });

  return row;
}

function sidebarRow(label, marker, active, onClick) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "channel";
  if (active) {
    button.classList.add("active");
  }

  const mark = document.createElement("span");
  mark.className = "marker";
  mark.textContent = marker;

  const text = document.createElement("span");
  text.textContent = label;

  button.append(mark, text);
  button.addEventListener("click", onClick);
  return button;
}

async function togglePicker() {
  if (!state.picking) {
    state.users = await invoke("users");
  }
  state.picking = !state.picking;
  await renderSidebar();
}

async function startDm(user) {
  try {
    const dm = await invoke("create_dm", { userId: user.id });
    state.picking = false;
    state.dms = await invoke("dms");
    await openDm(dm);
  } catch (error) {
    reportError(String(error));
  }
}

async function openDm(dm) {
  state.channel = { id: dm.id, kind: "dm" };
  state.channelTitle = dm.user.display_name;
  byId("channel-name").textContent = dm.user.display_name;
  setMainMode("channel");
  await renderSidebar();
  await loadChannel();
  await renderMembersPanel();
}

async function openChannel(channel) {
  state.channel = channel;
  state.channelTitle = channel.name;
  byId("channel-name").textContent = channel.name;
  setMainMode("channel");
  await renderSidebar();
  await loadChannel();
  await renderMembersPanel();
}

async function loadChannel() {
  state.messages = [];
  state.hasMore = false;
  renderMessages();

  const page = await invoke("list_messages", {
    channelId: state.channel.id,
    before: null,
    limit: 50,
  });
  state.messages = page.messages;
  state.hasMore = page.has_more;
  renderMessages();
  scrollToBottom();
}

function messageNode(message) {
  const author = state.userIndex.get(message.author_id) || {
    id: message.author_id,
    username: `user ${message.author_id}`,
    display_name: `user ${message.author_id}`,
  };

  const wrapper = document.createElement("div");
  wrapper.className = "message-row";
  wrapper.dataset.id = String(message.id);

  const avatar = avatarEl(author);
  avatar.addEventListener("click", () => openProfile(author));

  const content = document.createElement("div");
  content.className = "message";

  const head = document.createElement("div");
  head.className = "message-head";

  const authorName = document.createElement("span");
  authorName.className = "author";
  authorName.textContent = state.user && message.author_id === state.user.id
    ? "you"
    : author.display_name || author.username;

  const time = document.createElement("span");
  time.className = "time";
  time.textContent = new Date(message.created_at * 1000).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
  });

  const body = document.createElement("p");
  body.className = "body";
  body.textContent = message.body;

  head.append(authorName, time);
  content.append(head, body);
  wrapper.append(avatar, content);
  return wrapper;
}

function renderMessages() {
  const list = byId("messages");
  list.innerHTML = "";

  if (state.hasMore) {
    const older = document.createElement("button");
    older.type = "button";
    older.className = "load-older ghost small";
    older.textContent = "Load older messages";
    older.addEventListener("click", loadOlder);
    list.append(older);
  }

  if (!state.messages.length) {
    const empty = document.createElement("p");
    empty.className = "empty";
    empty.textContent = state.channel ? "No messages yet." : "Pick a conversation.";
    list.append(empty);
    return;
  }

  const fragment = document.createDocumentFragment();
  for (const message of state.messages) {
    fragment.append(messageNode(message));
  }
  list.append(fragment);
}

function appendMessage(message) {
  if (!state.channel || message.channel_id !== state.channel.id) {
    return;
  }
  if (state.messages.some((existing) => existing.id === message.id)) {
    return;
  }
  const list = byId("messages");
  const atBottom = list.scrollHeight - list.scrollTop - list.clientHeight < 40;
  const empty = list.querySelector(".empty");
  if (empty) {
    empty.remove();
  }
  state.messages.push(message);
  list.append(messageNode(message));
  if (atBottom) {
    scrollToBottom();
  }
}

function scrollToBottom() {
  const list = byId("messages");
  list.scrollTop = list.scrollHeight;
}

async function loadOlder() {
  if (!state.hasMore || !state.messages.length) {
    return;
  }
  const before = state.messages[0].id;
  const page = await invoke("list_messages", {
    channelId: state.channel.id,
    before,
    limit: 50,
  });

  const list = byId("messages");
  const previousHeight = list.scrollHeight;

  state.messages = [...page.messages, ...state.messages];
  state.hasMore = page.has_more;
  renderMessages();

  list.scrollTop = list.scrollHeight - previousHeight;
}

async function toggleVoice(channel) {
  try {
    if (state.voiceChannel === channel.id) {
      await invoke("leave_voice");
    } else {
      await invoke("join_voice", { channelId: channel.id });
    }
  } catch (error) {
    reportError(String(error));
  }
}

async function sendMessage(event) {
  event.preventDefault();
  const input = byId("message-input");
  const body = input.value.trim();
  if (!body || !state.channel) {
    return;
  }

  input.value = "";
  try {
    await invoke("send_message", { channelId: state.channel.id, body });
  } catch (error) {
    input.value = body;
    reportError(String(error));
  }
}

function fillProfile() {
  const name = state.user ? state.user.display_name : "";
  byId("profile-name").value = name;
  byId("profile-bio").value = state.user ? state.user.bio : "";
  byId("settings-avatar").textContent = initials(name || "?");
  byId("settings-name").textContent = name;
  byId("profile-error").hidden = true;
  state.pendingAvatar = null;
  state.pendingBanner = null;
  avatarHtml(byId("settings-avatar-preview"), state.user || {});
  const banner = byId("settings-banner-preview");
  banner.innerHTML = "";
  const url = mediaUrl(state.user && state.user.banner_url);
  if (url) {
    const img = document.createElement("img");
    img.src = url;
    banner.append(img);
  }
}

function toggleSettings(open) {
  const overlay = byId("settings-overlay");
  const showing = open ?? overlay.hidden;
  overlay.hidden = !showing;
  if (showing) {
    fillProfile();
    byId("profile-name").focus();
  }
}

async function uploadImage(file) {
  const buffer = await file.arrayBuffer();
  const bytes = Array.from(new Uint8Array(buffer));
  return invoke("upload_bytes", {
    filename: file.name,
    mime: file.type || "application/octet-stream",
    bytes,
  });
}

async function pickImage(inputId, previewId, slot) {
  const file = byId(inputId).files && byId(inputId).files[0];
  if (!file) {
    return;
  }

  try {
    const uploaded = await uploadImage(file);
    state[slot] = uploaded.url;
    avatarHtml(byId(previewId), { avatar_url: uploaded.url });
  } catch (error) {
    const node = byId("profile-error");
    node.textContent = String(error);
    node.hidden = false;
  }
}

async function saveProfile(event) {
  event.preventDefault();
  const displayName = byId("profile-name").value.trim();
  const bio = byId("profile-bio").value.trim();

  try {
    const user = await invoke("update_profile", {
      displayName,
      bio,
      avatar: state.pendingAvatar,
      banner: state.pendingBanner,
    });
    state.user = user;
    state.pendingAvatar = null;
    state.pendingBanner = null;
    byId("account-name").textContent = user.display_name || user.username;
    avatarHtml(byId("user-avatar"), user);
    toggleSettings(false);
  } catch (error) {
    const node = byId("profile-error");
    node.textContent = String(error);
    node.hidden = false;
  }
}

async function signOut() {
  await invoke("logout");
  byId("settings-overlay").hidden = true;
  byId("profile-overlay").hidden = true;
  byId("password").value = "";
  state.user = null;
  state.messages = [];
  state.channel = null;
  state.guild = null;
  byId("app").hidden = true;
  byId("auth").hidden = false;
  setAuthMode("login");
}

async function refreshVoiceOccupancy() {
  try {
    state.voiceOccupancy = await invoke("voice_occupancy");
  } catch {
    state.voiceOccupancy = [];
  }
  renderSidebar();
}

function voiceMemberRow(member) {
  const row = document.createElement("div");
  row.className = "voice-member";

  const name = document.createElement("span");
  name.className = "name";
  name.textContent = member.display_name || member.username;

  row.append(avatarEl(member), name);
  return row;
}

function updateVoiceTimer() {
  const node = byId("voice-timer");
  if (!state.voiceSince) {
    node.textContent = "";
    return;
  }
  const seconds = Math.floor((Date.now() - state.voiceSince) / 1000);
  const minutes = Math.floor(seconds / 60);
  node.textContent = `${minutes}:${String(seconds % 60).padStart(2, "0")}`;
}

function applyVoiceState(channelId, sharing, mic, deafened) {
  state.voiceChannel = channelId;
  state.sharing = Boolean(sharing);
  state.mic = mic !== false;
  state.deafened = Boolean(deafened);

  byId("mic-button").classList.toggle("muted", !state.mic);
  byId("deafen-button").classList.toggle("muted", state.deafened);

  const panel = byId("voice-panel");
  panel.hidden = !channelId;

  if (channelId) {
    const channel = state.channels.find((entry) => entry.id === channelId);
    const name = channel ? channel.name : "voice";
    byId("voice-title").textContent = name;
    byId("share-open").textContent = state.sharing ? "Stop sharing" : "Share screen";


    refreshVoiceOccupancy();

    if (!state.voiceSince) {
      state.voiceSince = Date.now();
      state.voiceTimer = setInterval(updateVoiceTimer, 1000);
      updateVoiceTimer();
    }
  } else {
    byId("share-menu").hidden = true;
    state.voiceSince = null;
    if (state.voiceTimer) {
      clearInterval(state.voiceTimer);
      state.voiceTimer = null;
    }
  }

  renderSidebar();
}

async function toggleShareMenu() {
  if (state.sharing) {
    await invoke("stop_share");
    return;
  }
  const menu = byId("share-menu");
  menu.hidden = !menu.hidden;
}

async function chooseShare(mode) {
  byId("share-menu").hidden = true;
  try {
    await invoke("share_screen", { mode });
  } catch (error) {
    reportError(String(error));
  }
}

function wire() {
  byId("auth-form").addEventListener("submit", (event) => {
    event.preventDefault();
    authenticate();
  });
  byId("toggle").addEventListener("click", () =>
    setAuthMode(authMode() === "register" ? "login" : "register"),
  );
  byId("composer").addEventListener("submit", sendMessage);
  byId("sign-out").addEventListener("click", signOut);
  byId("settings").addEventListener("click", () => toggleSettings());
  byId("user-avatar").addEventListener("click", () => toggleSettings());
  byId("settings-panel").addEventListener("submit", saveProfile);
  byId("profile-cancel").addEventListener("click", () => toggleSettings(false));
  byId("settings-overlay").addEventListener("click", (event) => {
    if (event.target === byId("settings-overlay")) {
      toggleSettings(false);
    }
  });
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      toggleSettings(false);
      byId("profile-overlay").hidden = true;
    }
  });
  byId("home-button").addEventListener("click", showHome);
  byId("voice-leave").addEventListener("click", () =>
    invoke("leave_voice").catch((error) => reportError(String(error))),
  );
  byId("share-open").addEventListener("click", toggleShareMenu);
  byId("mic-button").addEventListener("click", async () => {
    try {
      await invoke("set_mic", { enabled: !state.mic });
    } catch (error) {
      reportError(String(error));
    }
  });
  byId("deafen-button").addEventListener("click", async () => {
    try {
      await invoke("set_deafen", { enabled: !state.deafened });
    } catch (error) {
      reportError(String(error));
    }
  });
  byId("panel-toggle").addEventListener("click", () => {
    state.panelHidden = byId("app").classList.contains("panel-hidden");
    applyPanelVisibility();
  });
  byId("profile-close").addEventListener("click", () => {
    byId("profile-overlay").hidden = true;
  });
  byId("profile-overlay").addEventListener("click", (event) => {
    if (event.target === byId("profile-overlay")) {
      byId("profile-overlay").hidden = true;
    }
  });
  byId("avatar-pick").addEventListener("click", () => byId("avatar-file").click());
  byId("banner-pick").addEventListener("click", () => byId("banner-file").click());
  byId("avatar-file").addEventListener("change", () =>
    pickImage("avatar-file", "settings-avatar-preview", "pendingAvatar"),
  );
  byId("banner-file").addEventListener("change", () =>
    pickImage("banner-file", "settings-banner-preview", "pendingBanner"),
  );
  if (typeof ResizeObserver !== "undefined") {
    new ResizeObserver(() => applyPanelVisibility()).observe(byId("app"));
  }
  window.addEventListener("resize", applyPanelVisibility);
  for (const button of byId("share-menu").querySelectorAll("button[data-share]")) {
    button.addEventListener("click", () => chooseShare(button.dataset.share));
  }

  if (listen) {
    listen("message_new", (event) => appendMessage(event.payload));
    listen("voice_changed", () => refreshVoiceOccupancy());
    listen("presence_changed", () => {
      if (state.view === "home") {
        renderHomeUsers();
      } else {
        renderMembersPanel();
      }
    });
    listen("voice_state", (event) => {
      applyVoiceState(
        event.payload.channel_id,
        event.payload.sharing,
        event.payload.mic,
        event.payload.deafened,
      );
      if (event.payload.error) {
        reportError(event.payload.error);
      }
    });
  }
}

async function boot() {
  if (!invoke) {
    byId("auth-hint").textContent = "this build has no Tauri bridge";
    return;
  }

  wire();
  setAuthMode("login");

  try {
    const user = await invoke("me");
    await enterApp(user);
  } catch (error) {
    showError(String(error));
    byId("username").focus();
  }
}

boot();
