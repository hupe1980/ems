"use strict";
const en = {
  linkType:"Connection", serialBus:"Serial bus", title:"Set up the grid connection", code:"Gateway access code", sign:"Sign in", role:"Who is setting up?", resident:"Household", installer:"Installer", handover:"After commissioning, open the handover sheet in Setup.", contact:"Support contact (optional)", connection:"Grid connection", phases:"I confirm this is a three-phase connection", fuse:"Main fuse per phase (A)", device:"Connection meter", meterHint:"The address of the meter, or of the inverter it is connected to. The device is recognised automatically.", where:"Port and Modbus unit", auto:"automatic", same:"same as the connection meter", reads:"What your devices measure right now", compare:"Compare these values with the devices' own displays.", config:"Configuration", address:"IP address", tariff:"Fixed tariff", energy:"Net energy price (ct/kWh)", network:"Net network charge (ct/kWh)", standing:"Standing charge (€/year)", roof:"Observe solar PV", storage:"Observe battery", roofSize:"Installed array (kWp)", storageSize:"Usable capacity (kWh)", power:"AC nameplate power (kW)", date:"Commissioning date on installation sheet", others:"Solar plants of others on the building (kWp, 0 = none)", othersHint:"Counts plants commissioned within the same twelve calendar months. It decides how much this roof may feed in (§ 9 Abs. 3 EEG).", observe:"Observation mode", authorityHint:"The gateway reads solar output and battery state of charge. The independently commissioned controller continues to enforce the grid limits.", authority:"Responsible controller on installation sheet", review:"Review devices", apply:"Install and restart gateway", cancel:"Back"
};
const words = [...document.querySelectorAll("[data-word]")];
const de = Object.fromEntries(words.map(el => [el.dataset.word, el.textContent]));
let english = (new URLSearchParams(location.search).get("lang") || navigator.language).startsWith("en");
const el = (id) => document.getElementById(id);
const form = el("meter");
let proposal = null, review = null, applying = false;
// What the page writes itself, in both languages.
const say2 = (german, inEnglish) => english ? inEnglish : german;
const hints = {auto:["automatisch", en.auto], same:["wie der Anschlusszähler", en.same]};
function language() {
  document.documentElement.lang = english ? "en" : "de";
  const labels = english ? en : de;
  words.forEach(node => {node.textContent = labels[node.dataset.word];});
  document.querySelectorAll("[data-hint]").forEach(node => {node.placeholder = hints[node.dataset.hint][english ? 1 : 0];});
  document.title = labels.title;
  if (review) show();
  el("language").textContent = english ? "Deutsch" : "English";
}
el("language").onclick = () => { english = !english; language(); };
language();
function say(text) { el("status").textContent = text; }
async function request(path, body) {
  const opts = body == null ? {} : {method:"POST", headers:{"content-type":"application/json"}, body:JSON.stringify(body)};
  const result = await fetch(path, opts);
  if (!result.ok) {
    if (result.status === 401) {el("login").hidden = false; form.hidden = true; el("review").hidden = true;}
    const refusal = await result.json().catch(() => null);
    throw new Error(refusal?.detail || result.statusText);
  }
  return result.status === 204 ? null : result.json();
}
async function ready() {
  const receipt = await request("/v1/commissioning/change");
  const buses = await request("/v1/commissioning/serial-buses");
  form.elements.bus.replaceChildren(...buses.map(name => new Option(name, name)));
  el("meter-connection").hidden = !buses.length;
  el("login").hidden = true; form.hidden = !!review;
  el("review").hidden = !review;
  // A browser may have filled the form in again without saying so.
  form.onchange();
  if (receipt?.outcome === "restored") say(english ? "Previous configuration restored. Check the selected devices, connections and Modbus units." : "Vorherige Konfiguration wiederhergestellt. Gewählte Geräte, Verbindungen und Modbus-Units prüfen.");
}
el("login").onsubmit = async event => {
  event.preventDefault();
  try {
    await request("/v1/session", {token:event.target.elements.token.value.trim()});
    event.target.reset(); say(""); await ready();
  } catch (error) {say(error.message);}
};
// Where a device is. What is left empty is found by the gateway.
function endpoint(prefix) {
  const f = form.elements, unit = f[prefix+"unit"].value;
  return {host:f[prefix+"host"].value.trim() || null, port:Number(f[prefix+"port"].value) || null, unit:unit === "" ? null : Number(unit)};
}
const names = {meter:["Netzanschluss", "Grid connection"], pv:["PV-Anlage", "Solar PV"], battery:["Speicher", "Battery"]};
const ways = {meter:[["Bezug", "bought"], ["Einspeisung", "fed in"]], pv:[["Verbrauch", "consumed"], ["Erzeugung", "produced"]], battery:[["lädt", "charging"], ["entlädt", "discharging"]]};
function show() {
  const pick = pair => pair[english ? 1 : 0];
  const number = value => Math.round(Math.abs(value)).toLocaleString(english ? "en" : "de");
  const add = (parent, tag, text, kind) => {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    if (kind) node.className = kind;
    parent.append(node);
    return node;
  };
  el("readings").replaceChildren();
  let device = null;
  for (const r of review.readings) {
    const row = add(el("readings"), "li");
    add(row, "span", pick(names[r.asset]));
    const watts = r.power_w == null ? null : Math.round(r.power_w);
    const way = watts ? " " + pick(ways[r.asset][watts > 0 ? 0 : 1]) : "";
    add(row, "strong", (watts == null ? "—" : number(watts) + "\u00a0W" + way) + (r.soc_percent == null ? "" : " · " + number(r.soc_percent) + "\u00a0%"));
    // One hybrid inverter is three rows, and is named once.
    if (r.device !== device) add(row, "small", device = r.device);
    if (watts == null) add(row, "small", say2("Kein Messwert. Prüfen Sie das Gerät, bevor Sie einrichten.", "No reading. Check the device before you install."), "warn");
  }
  const unproven = review.readings.some(r => r.evidence === "manual");
  el("evidence").hidden = !unproven;
  el("evidence").textContent = say2("Dieses Gerät wird nach dem Dokument des Herstellers gelesen. Bestätigt an einem echten Gerät ist das noch nicht: Vergleichen Sie jeden Wert.", "This device is read by the manufacturer's document. That has not been confirmed on a real device yet, so compare every value.");
  const ticked = [...el("questions").querySelectorAll("input")].map(box => box.checked);
  el("questions").replaceChildren();
  review.questions.forEach((question, index) => {
    const label = add(el("questions"), "label"), box = add(label, "input");
    box.type = "checkbox"; box.checked = ticked[index] ?? false; box.onchange = gate;
    add(label, "span", say2("Ich habe geprüft, dass " + question.de, "I have checked that " + question.en));
  });
  el("block").textContent = review.toml;
  gate();
}
function gate() {
  el("cancel").disabled = applying;
  el("apply").disabled = applying || [...el("questions").querySelectorAll("input")].some(box => !box.checked);
}
function selectedAsset(key) {
  const f = form.elements;
  if (!f[key].checked) return null;
  return {...endpoint(key+"_"), size:f[key+"_size"].valueAsNumber, power_kw:f[key+"_power"].valueAsNumber, commissioned:f[key+"_date"].value, ...(key === "roof" && f.roof_others.value !== "" ? {others_kwp:f.roof_others.valueAsNumber} : {})};
}
form.onchange = () => {
  const f = form.elements;
  const serial = f.link.value === "serial";
  el("meter-tcp").hidden = f.host.disabled = f.port.disabled = serial;
  f.port.parentElement.hidden = serial;
  el("meter-bus").hidden = f.bus.disabled = !serial;
  f.unit.min = serial ? 1 : 0; f.unit.max = serial ? 247 : 255;
  el("handover").hidden = f.role.value !== "installer";
  for (const key of ["roof", "storage"]) {
    const group = el(key+"-fields");
    // Without a network meter there is no device to share.
    f[key+"_host"].required = serial;
    group.hidden = group.disabled = !f[key].checked;
  }
  el("authority").hidden = el("authority").disabled = !(f.roof.checked || f.storage.checked);
};
form.onsubmit = async event => {
  event.preventDefault();
  const submit = form.querySelector("button");
  submit.disabled = true;
  say(say2("Geräte werden gelesen. Das dauert einige Sekunden …", "Reading the devices. This takes a few seconds …"));
  const f = form.elements;
  try {
    const r = await request("/v1/commissioning/first-meter", {
      ...(f.link.value === "serial" ? {serial_bus:f.bus.value, unit:endpoint("").unit} : endpoint("")), roof:selectedAsset("roof"), storage:selectedAsset("storage"), external_limit_controller:el("authority").disabled ? null : f.controller.value.trim(),
      phases:f.phases.checked ? 3 : 0, fuse_a:f.fuse.valueAsNumber,
      energy_ct:f.energy.valueAsNumber, network_ct:f.network.valueAsNumber, standing_eur:f.standing.valueAsNumber, support:f.support.value.trim()
    });
    proposal = r.proposal; review = r; say(""); form.hidden = true; el("review").hidden = false;
    el("questions").replaceChildren(); show(); el("device").focus();
  } catch (error) {say(error.message);}
  finally {submit.disabled = false;}
};
el("cancel").onclick = () => {proposal = review = null; el("review").hidden = true; form.hidden = false; form.querySelector("button").focus();};
el("apply").onclick = async () => {
  if (!proposal || applying) return;
  const id = proposal;
  applying = true; gate();
  try {
    await request("/v1/commissioning/change", {id});
  } catch (error) {
    if (!(error instanceof TypeError)) {say(error.message); applying = false; gate(); return;}
  }
  say(english ? "Waiting for device readings…" : "Gerätemessungen ausstehend…");
  const deadline = Date.now() + 200000;
  const poll = async () => {
    try {
      const receipt = await request("/v1/commissioning/change");
      if (receipt?.id === id && receipt.outcome !== "restarting") {
        history.replaceState(null, "", "/?lang=" + (english ? "en" : "de") + "#setup");
        location.reload();
        return;
      }
    } catch { /* listener is restarting */ }
    if (Date.now() > deadline) {
      say(english ? "Gateway unavailable. Check its connection, then retry this confirmation." : "Gateway nicht erreichbar. Verbindung prüfen und Bestätigung erneut senden.");
      applying = false; gate();
      return;
    }
    setTimeout(poll, 1000);
  };
  poll();
};
ready().catch(() => {});
