const tauri = window.__TAURI__;
const invoke = tauri?.core?.invoke;
const listen = tauri?.event?.listen;

const state = {
  user: null,
  channels: [],
  channel: null,
  messages: [],
  hasMore: false,
  voiceChannel: null,
};

const byId = (id) => document.getElementById(id);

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

async function enterApp(user) {
  state.user = user;
  byId("auth").hidden = true;
  byId("app").hidden = false;
  byId("account-name").textContent = user.display_name || user.username;

  const guilds = await invoke("guilds");
  if (!guilds.length) {
    byId("guild-name").textContent = "No server";
    return;
  }

  state.channels = guilds[0].channels;
  byId("guild-name").textContent = guilds[0].name;
  renderChannels();

  const firstText = state.channels.find((channel) => channel.kind === "text");
  if (firstText) {
    await openChannel(firstText);
  }

  invoke("connect_events").catch(() => {
    byId("connection").textContent = "offline";
  });
}

function renderChannels() {
  const list = byId("channels");
  list.innerHTML = "";

  for (const channel of state.channels) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "channel";
    if (state.channel && state.channel.id === channel.id) {
      button.classList.add("active");
    }
    if (state.voiceChannel === channel.id) {
      button.classList.add("active");
    }

    const marker = document.createElement("span");
    marker.className = "marker";
    marker.textContent = channel.kind === "voice" ? "\u25B6" : "#";

    const label = document.createElement("span");
    label.textContent = channel.name;

    button.append(marker, label);
    button.addEventListener("click", () => {
      if (channel.kind === "text") {
        openChannel(channel);
      } else {
        toggleVoice(channel);
      }
    });
    list.append(button);
  }
}

async function openChannel(channel) {
  state.channel = channel;
  state.messages = [];
  state.hasMore = false;
  byId("channel-name").textContent = channel.name;
  renderChannels();
  renderMessages();

  const page = await invoke("list_messages", { channelId: channel.id, before: null, limit: 50 });
  state.messages = page.messages;
  state.hasMore = page.has_more;
  renderMessages();
  scrollToBottom();
}

function messageNode(message) {
  const wrapper = document.createElement("div");
  wrapper.className = "message";
  wrapper.dataset.id = String(message.id);

  const head = document.createElement("div");
  head.className = "message-head";

  const author = document.createElement("span");
  author.className = "author";
  author.textContent = state.user && message.author_id === state.user.id ? "you" : `user ${message.author_id}`;

  const time = document.createElement("span");
  time.className = "time";
  time.textContent = new Date(message.created_at * 1000).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
  });

  const body = document.createElement("p");
  body.className = "body";
  body.textContent = message.body;

  head.append(author, time);
  wrapper.append(head, body);
  return wrapper;
}

function renderMessages() {
  const list = byId("messages");
  const older = byId("load-older");
  list.innerHTML = "";
  older.hidden = !state.hasMore;
  list.append(older);

  if (!state.messages.length) {
    const empty = document.createElement("p");
    empty.className = "empty";
    empty.textContent = "No messages yet.";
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
  const empty = list.querySelector(".empty");
  if (empty) {
    empty.remove();
  }
  state.messages.push(message);
  list.append(messageNode(message));
  scrollToBottom();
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
    byId("connection").textContent = String(error);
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
    byId("connection").textContent = String(error);
  }
}

function fillProfile() {
  byId("profile-name").value = state.user ? state.user.display_name : "";
  byId("profile-bio").value = state.user ? state.user.bio : "";
  byId("profile-error").hidden = true;
}

function toggleProfile(open) {
  const panel = byId("profile-panel");
  const showing = open ?? panel.hidden;
  panel.hidden = !showing;
  if (showing) {
    fillProfile();
    byId("profile-name").focus();
  }
}

async function saveProfile(event) {
  event.preventDefault();
  const displayName = byId("profile-name").value.trim();
  const bio = byId("profile-bio").value.trim();

  try {
    const user = await invoke("update_profile", { displayName, bio });
    state.user = user;
    byId("account-name").textContent = user.display_name || user.username;
    toggleProfile(false);
  } catch (error) {
    const node = byId("profile-error");
    node.textContent = String(error);
    node.hidden = false;
  }
}

async function signOut() {
  await invoke("logout");
  state.user = null;
  state.messages = [];
  state.channel = null;
  byId("app").hidden = true;
  byId("auth").hidden = false;
  setAuthMode("login");
}

function applyVoiceState(channelId) {
  state.voiceChannel = channelId;
  renderChannels();
  byId("connection").textContent = channelId ? "sharing screen" : "connected";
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
  byId("load-older").addEventListener("click", loadOlder);
  byId("sign-out").addEventListener("click", signOut);
  byId("account-name").addEventListener("click", () => toggleProfile());
  byId("profile-panel").addEventListener("submit", saveProfile);
  byId("profile-cancel").addEventListener("click", () => toggleProfile(false));

  if (listen) {
    listen("message_new", (event) => appendMessage(event.payload));
    listen("voice_state", (event) => {
      applyVoiceState(event.payload.channel_id);
      if (event.payload.error) {
        byId("connection").textContent = event.payload.error;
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
