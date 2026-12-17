"use strict";

// The horizontal and vertical renders share a twelve-second backing track.
const styles = [
  ["perseid", "Perseid", "Signature", "流星 星空 shooting stars"],
  ["sakura-tea", "Sakura Tea", "Seasons", "樱花 春 spring cherry blossom"],
  ["nocturnal-rose", "Nocturnal Rose", "Signature", "玫瑰 lantern"],
  ["side-a", "Side A", "Signature", "唱片 vinyl spectrum record"],
  ["jade-moon", "Jade Moon", "Holidays", "中秋节 mid-autumn mooncake rabbit"],
  ["vermilion", "Vermilion", "Signature", "水墨 ink swifts"],
  ["christmas-eve", "Christmas Eve", "Holidays", "圣诞节 winter snow bells"],
  ["lantern-river", "Lantern River", "Holidays", "元宵节 灯笼 lantern festival"],
  ["celestial-bloom", "Celestial Bloom", "Signature", "蝴蝶 butterfly flowers"],
  ["witching-hour", "Witching Hour", "Holidays", "万圣节 halloween pumpkin bats"],
  ["maple-streetcar", "Maple Streetcar", "Seasons", "秋 枫叶 autumn fall"],
  ["sidereal", "Sidereal", "Signature", "星空 stars"],
  ["rose-garden", "Rose Garden", "Signature", "玫瑰 flowers petals"],
  ["lion-dance", "Lion Dance", "Holidays", "春节 新年 舞狮 lunar chinese new year"],
  ["glass-summer", "Glass Summer", "Seasons", "夏 风铃 sea hydrangea"],
  ["lijiang-nocturne", "Lijiang Nocturne", "Signature", "丽江 古城 lantern"],
  ["frostbound", "Frostbound", "Seasons", "冬 snow winter"],
  ["star-thread", "Star Thread", "Minimal", "透明 星光 gold stars sparkle"],
  ["petal-post", "Petal Post", "Minimal", "透明 樱花 pink sakura blossom"],
  ["mint-signal", "Mint Signal", "Minimal", "透明 频谱 spectrum audio meter"],
  ["sunprint", "Sunprint", "Minimal", "透明 复古 pop retro text only"],
  ["inkstone", "Inkstone", "Minimal", "透明 水墨 brush calligraphy text only"],
  ["clear-voice", "Clear Voice", "Minimal", "透明 字幕 subtitles captions text only"],
  ["folia-night", "Folia Night", "Essentials"],
  ["apple-music", "Apple Music-like", "Essentials"],
  ["pink-outline", "Pink Outline", "Essentials"],
  ["bold-center", "Bold Center", "Essentials"],
  ["quiet-reveal", "Quiet Reveal", "Essentials"],
  ["focus-emphasis", "Focus Emphasis", "Essentials"],
  ["default", "Default", "Essentials"]
].map(([id, name, category, keywords = ""]) => {
  const vertical = category !== "Essentials" && id !== "side-a";
  const terms = [id, name, category, keywords, vertical ? "vertical 竖排" : ""];
  return {id, name, category, vertical, search: terms.join(" ").toLowerCase().replaceAll("-", " ")};
});

const paths = {
  close: '<path d="m6 6 12 12M6 18 18 6"/>',
  layers: '<path d="m2 7 10-5 10 5-10 5Zm0 5 10 5 10-5M2 17l10 5 10-5"/>',
  photo: '<rect x="3" y="3" width="18" height="18" rx="3"/><circle cx="9" cy="9" r="2"/><path d="m21 15-5-5-11 11"/>',
  wide: '<rect x="2" y="5" width="20" height="14" rx="2"/>',
  tall: '<rect x="5" y="2" width="14" height="20" rx="2"/>',
  heart: '<path d="M20.5 5.4a5.55 5.55 0 0 0-7.9 0l-.6.7-.6-.7a5.55 5.55 0 0 0-7.9 7.8l8.5 8 8.5-8a5.55 5.55 0 0 0 0-7.8Z"/>',
  search: '<circle cx="10.5" cy="10.5" r="7.25"/><path d="m16 16 5 5"/>',
  stars: '<path d="M10 4C9 11 8 12 2 13c6 1 7 2 8 9 1-7 2-8 8-9-6-1-7-2-8-9ZM19 2v6m-3-3h6"/>',
  leaf: '<path d="M21 3C16 8 4 2 4 14a7 7 0 0 0 7 6C22 20 21 9 21 3ZM3 22l12-11"/>',
  gift: '<rect x="2" y="8" width="20" height="4" rx="1"/><path d="M4 12v9h16v-9M12 8v13M12 8C3 9 4 2 7.5 2Q11 2 12 8c9 1 8-6 4.5-6Q13 2 12 8Z"/>',
  type: '<path d="M3 20 10 4l7 16M6 14h8M16 9h5m-2.5 0v11M16 20h5"/>',
  play: '<path d="M7 4v16l13-8Z" fill="currentColor"/>',
  pause: '<path d="M8 5v14m8-14v14" stroke-width="4.5" stroke-linecap="butt"/>',
  prev: '<path d="M5 5v14m14-14v14L8 12Z" fill="currentColor"/>',
  next: '<path d="M19 5v14M5 5v14l11-7Z" fill="currentColor"/>',
  shuffle: '<path d="M3 6h2.5C11.5 6 12.5 18 18 18h3m-3-3 3 3-3 3M3 18h2.5q2 0 4-3m5-6q2-3 4-3H21m-3-3 3 3-3 3"/>',
  mute: '<path d="M3 9h4l5-4v14l-5-4H3Zm13 1 5 5m-5 0 5-5"/>',
  sound: '<path d="M3 9h4l5-4v14l-5-4H3Zm13 0q3 3 0 6m3-9q6 6 0 12"/>',
  expand: '<path d="M4 9V4h5m6 0h5v5m0 6v5h-5m-6 0H4v-5"/>',
  shrink: '<path d="M4 9h5V4m6 0v5h5m0 6h-5v5m-6 0v-5H4"/>'
};
const icon = name => '<svg viewBox="0 0 24 24" aria-hidden="true">' + paths[name] + '</svg>';
const $ = id => document.getElementById(id);
const media = file => "media/" + file;
const player = $("player"), video = $("clip"), slider = $("seek");
const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
const filters = document.querySelectorAll("[data-filter]");
document.querySelectorAll("[data-icon]").forEach(el => el.insertAdjacentHTML("afterbegin", icon(el.dataset.icon)));
$("total").textContent = styles.length;

let saved = new Set();
try {
  saved = new Set(JSON.parse(localStorage.getItem("lyra.gallery.saved") || "[]"));
} catch { /* Private windows can disable local storage. */ }
let active, category = "All", visible = styles, touring = false, preferVertical = false;

// Minimal styles draw alpha over a studio swatch. Other packages use a second
// native render with the OBS transparency switch enabled.
const backgrounds = $("backdrops").querySelectorAll("[data-bg]");
let transparent = location.hash === "#transparent";
let surface = "grid", pictureURL, pictureRequest = 0;
function thumbnail(style) {
  return media(style.id + (transparent && style.category !== "Minimal" ? "-overlay.webp" : ".webp"));
}
function showSurface() {
  document.body.dataset.bg = transparent ? surface : "studio";
  $("transparent").setAttribute("aria-checked", transparent);
  backgrounds.forEach(b => b.setAttribute("aria-pressed", transparent && b.dataset.bg === surface));
  $("my-image").hidden = $("remove-image").hidden = !pictureURL;
  const label = pictureURL ? "Replace image" : "Your image";
  $("choose-image").querySelector("span").textContent = label;
  $("choose-image").setAttribute("aria-label", label);
  $("image-error").hidden = true;
}
function background(enabled, name = surface) {
  const changed = transparent !== enabled;
  transparent = enabled;
  surface = name;
  showSurface();
  if (!changed) return;
  // Switching between swatches or pictures never restarts the media.
  if (active.category !== "Minimal") load(active, video.currentTime, !video.paused);
  $("cards").querySelectorAll("img").forEach((img, i) => {
    img.src = thumbnail(visible[i]);
  });
}
$("transparent").onclick = () => background(!transparent);
backgrounds.forEach(button => button.onclick = () => background(true, button.dataset.bg));
$("choose-image").onclick = () => $("picture").click();
$("remove-image").onclick = () => {
  ++pictureRequest;
  URL.revokeObjectURL(pictureURL);
  pictureURL = null;
  document.body.style.removeProperty("--picture");
  background(transparent, surface === "picture" ? "grid" : surface);
};
async function useImage(file) {
  const request = ++pictureRequest;
  const url = URL.createObjectURL(file);
  const image = new Image();
  image.src = url;
  try {
    await image.decode();
  } catch {
    URL.revokeObjectURL(url);
    if (request === pictureRequest) $("image-error").hidden = false;
    return;
  }
  if (request !== pictureRequest) {
    URL.revokeObjectURL(url);
    return;
  }
  if (pictureURL) URL.revokeObjectURL(pictureURL);
  pictureURL = url;
  document.body.style.setProperty("--picture", 'url("' + url + '")');
  $("my-image").title = file.name;
  background(true, "picture");
}
$("picture").onchange = event => {
  const file = event.target.files[0];
  if (file) useImage(file);
  event.target.value = "";
};
player.ondragover = event => {
  if (!event.dataTransfer.types.includes("Files")) return;
  event.preventDefault();
  player.classList.add("drop");
};
player.ondragleave = event => {
  if (!player.contains(event.relatedTarget)) player.classList.remove("drop");
};
player.ondrop = event => {
  event.preventDefault();
  player.classList.remove("drop");
  const file = event.dataTransfer.files[0];
  if (file) useImage(file);
};

function control(id, glyph, name, shortcut) {
  const button = $(id);
  button.innerHTML = icon(glyph);
  button.setAttribute("aria-label", name);
  button.title = name + (shortcut ? " (" + shortcut + ")" : "");
}

function markActive() {
  const only = visible.length === 1 && visible[0] === active;
  for (const id of ["shuffle","prev","next"]) $(id).disabled = !visible.length || only;
  for (const card of $("cards").children) {
    const button = card.querySelector(".choose");
    const selected = card.dataset.id === active.id;
    button.setAttribute("aria-current", selected);
    const wave = button.querySelector(".wave");
    if (selected && !wave) button.querySelector(".caption").prepend(player.querySelector(".wave").cloneNode(true));
    if (!selected) wave?.remove();
  }
}

function filter() {
  const terms = $("query").value.trim().toLowerCase().replaceAll("-", " ").split(/\s+/);
  visible = styles.filter(style => {
    const matches = category === "All" || category === style.category || (category === "Saved" && saved.has(style.id));
    return matches && terms.every(term => style.search.includes(term));
  });
  filters.forEach(b => b.setAttribute("aria-pressed", b.dataset.filter === category));
  $("cards").replaceChildren(...visible.map(style => {
    const card = document.createElement("div");
    card.className = "card";
    card.dataset.id = style.id;
    if (style.category === "Minimal") card.classList.add("minimal");
    card.innerHTML = '<button class="choose"><span class="art"><img alt="" loading="lazy" src="' +
      thumbnail(style) + '"></span><span class="caption">' + style.name +
      '</span></button><button class="save">' + icon("heart") + '</button>';
    card.querySelector(".choose").onclick = () => select(style);
    const save = card.querySelector(".save");
    const update = () => {
      const isSaved = saved.has(style.id);
      save.setAttribute("aria-pressed", isSaved);
      save.title = (isSaved ? "Unsave " : "Save ") + style.name;
      save.setAttribute("aria-label", save.title);
    };
    update();
    save.onclick = () => {
      if (saved.has(style.id)) saved.delete(style.id);
      else saved.add(style.id);
      try { localStorage.setItem("lyra.gallery.saved", JSON.stringify([...saved])); } catch {}
      update();
      if (category === "Saved") filter();
    };
    return card;
  }));
  markActive();
  $("empty").hidden = visible.length !== 0;
  $("empty").querySelector("p").textContent = category === "Saved" && !saved.size
    ? "Use the heart on a style to save it here." : "No styles match your search.";
  $("tour").disabled = !visible.length;
  if (touring && !visible.length) tour(false);
}
filters.forEach(button => button.onclick = () => {
  category = button.dataset.filter;
  filter();
});
$("query").oninput = filter;
$("reset").onclick = () => { $("query").value = ""; category = "All"; filter(); };

function tour(on) {
  touring = on;
  video.loop = !on;
  $("tour").setAttribute("aria-pressed", on);
  $("tour").innerHTML = icon(on ? "pause" : "play") + "<span>" + (on ? "Stop all" : "Play all") + "</span>";
}
function playback() {
  document.body.classList.toggle("paused", video.paused);
  control("toggle", video.paused ? "play" : "pause", video.paused ? "Play" : "Pause", "Space");
}
function play() {
  video.play().catch(err => {
    if (err.name !== "AbortError") playback();
  });
}
function sound() {
  control("sound", video.muted ? "mute" : "sound", video.muted ? "Unmute" : "Mute", "M");
}
const clock = t => Math.floor(t / 60) + ":" + String(Math.floor(t % 60)).padStart(2, "0");
function progress() {
  const length = video.duration || 12;
  slider.max = length;
  slider.value = video.currentTime;
  slider.style.setProperty("--played", (100 * video.currentTime / length) + "%");
  slider.setAttribute("aria-valuetext", clock(video.currentTime));
  $("elapsed").textContent = clock(video.currentTime);
  $("duration").textContent = clock(length);
}
function load(style, position, autoplay) {
  active = style;
  const portrait = preferVertical && style.vertical;
  $("error").hidden = true;
  $("title").textContent = style.name;
  $("wide").setAttribute("aria-pressed", !portrait);
  $("tall").setAttribute("aria-pressed", portrait);
  $("tall").disabled = !style.vertical;
  $("tall").title = style.vertical ? "Vertical lyrics" : "Horizontal layout only";
  player.classList.toggle("portrait", portrait);
  const minimal = style.category === "Minimal";
  player.classList.toggle("minimal", minimal);
  player.dataset.id = style.id;
  player.style.setProperty("--back", 'url("' + media(style.id + ".webp") + '")');
  video.setAttribute("aria-label", style.name + (portrait ? " vertical" : " horizontal") + " preview");
  video.src = media(style.id + (portrait ? "-v" : "") + (transparent || minimal ? ".webm" : ".mp4"));
  video.currentTime = position;
  if (autoplay) play();
  playback();
  markActive();
}
function reveal() {
  if (player.getBoundingClientRect().top < 0 && !document.fullscreenElement) {
    window.scrollTo({top: 0, behavior: reduced ? "instant" : "smooth"});
  }
}
function select(style) {
  load(style, 0, true);
  reveal();
}
function step(dir) {
  if (!visible.length) return;
  const index = visible.indexOf(active);
  const at = index < 0 ? (dir > 0 ? 0 : visible.length - 1) : index + dir;
  load(visible[(at + visible.length) % visible.length], 0, true);
}
$("tour").onclick = () => {
  tour(!touring);
  if (touring) select(visible[0]);
  else video.pause();
};
$("shuffle").onclick = () => {
  const others = visible.filter(s => s !== active);
  if (others.length) select(others[Math.floor(Math.random() * others.length)]);
};
$("prev").onclick = () => step(-1);
$("next").onclick = () => step(1);
for (const id of ["wide","tall"]) {
  $(id).onclick = () => {
    preferVertical = id === "tall";
    if (player.classList.contains("portrait") !== preferVertical)
      load(active, video.currentTime, !video.paused);
  };
}
$("toggle").onclick = () => video.paused ? play() : video.pause();
video.onclick = () => $("toggle").click();
$("sound").onclick = () => { video.muted = !video.muted; };
slider.oninput = () => { video.currentTime = Number(slider.value); progress(); };
video.ontimeupdate = video.onloadedmetadata = progress;
video.onplay = video.onpause = playback;
video.onvolumechange = sound;
video.onended = () => { if (touring) step(1); };
video.onerror = () => { $("error").hidden = false; tour(false); };
$("retry").onclick = () => select(active);
function fullscreen() {
  const full = Boolean(document.fullscreenElement);
  control("expand", full ? "shrink" : "expand", full ? "Exit fullscreen" : "Enter fullscreen", "F");
}
$("expand").hidden = !document.fullscreenEnabled && !video.webkitEnterFullscreen;
$("expand").onclick = () => {
  if (document.fullscreenElement) document.exitFullscreen();
  else if (document.fullscreenEnabled) player.requestFullscreen();
  else video.webkitEnterFullscreen();
};
document.onfullscreenchange = fullscreen;
document.addEventListener("keydown", event => {
  if (event.metaKey || event.ctrlKey || event.altKey || event.target.matches("input")) return;
  const key = event.key.toLowerCase();
  if (key === " " && event.target.matches("button")) return;
  const action = {" ": "toggle", arrowleft: "prev", arrowright: "next", m: "sound", f: "expand", t: "transparent"}[key];
  if (action && !$(action).hidden) {
    event.preventDefault();
    $(action).click();
  }
});
tour(false);
sound();
fullscreen();
showSurface();
load(styles[0], reduced ? 2.15 : 0.7, !reduced);
filter();
