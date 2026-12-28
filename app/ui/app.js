import { drawChart } from "./chart.js";
import * as format from "./format.js";

const { invoke } = window.__TAURI__.core;
const { openUrl } = window.__TAURI__.opener;

const screen = document.querySelector("#screen");
const notice = document.querySelector("#notice");
let noticeTimer;

function notify(text) {
  notice.textContent = text;
  notice.hidden = false;
  clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => (notice.hidden = true), 6000);
}

/** Runs a task with its button disabled, and reports any failure. */
async function run(button, task) {
  if (button) button.disabled = true;
  try {
    await task();
  } catch (reason) {
    notify(format.error(String(reason)));
  } finally {
    if (button) button.disabled = false;
  }
}

function show(template) {
  screen.replaceChildren(document.querySelector(template).content.cloneNode(true));
  scrollTo(0, 0);
  return {
    find: (selector) => screen.querySelector(selector),
    field: (name) => screen.querySelector(`[data-field="${name}"]`),
    on: (action, task) => {
      const button = screen.querySelector(`[data-action="${action}"]`);
      button.addEventListener("click", () => run(button, task));
    },
    onSubmit: (task) => {
      const form = screen.querySelector("form");
      form.addEventListener("submit", (event) => {
        event.preventDefault();
        document.activeElement.blur(); // Closes the keyboard.
        run(form.querySelector("button"), () => task(form));
      });
    },
  };
}

function describeCheck(node, product) {
  const failed = product.last_error !== null;
  node.classList.toggle("failed", failed);
  node.textContent = failed
    ? `${format.store(product.store)} · ${format.error(product.last_error)}`
    : `${format.store(product.store)} · Revisado el ${format.dateTime(product.checked_at)}`;
}

function connectScreen() {
  const view = show("#connect-screen");
  view.onSubmit(async (form) => {
    await invoke("connect", { address: form.address.value, token: form.token.value });
    await route();
  });
}

function productRow(product) {
  const row = document.querySelector("#product-row").content.cloneNode(true);
  row.querySelector("a").href = `#/product/${product.id}`;
  row.querySelector(".title").textContent = product.title;
  row.querySelector(".price").textContent = format.price(product.price_cents);
  describeCheck(row.querySelector(".detail"), product);
  return row;
}

async function listScreen(server) {
  const view = show("#list-screen");
  view.field("server").textContent = new URL(server).host;

  async function refresh() {
    const products = await invoke("products");
    const list = view.find(".products");
    // The user may have moved to another screen in the meantime.
    if (!list) return;
    list.replaceChildren(...products.map(productRow));
    view.find(".empty").hidden = products.length > 0;
  }
  view.on("refresh", refresh);
  view.on("disconnect", async () => {
    if (!confirm("¿Desconectar de este servidor? Tus productos seguirán en él.")) return;
    await invoke("disconnect");
    await route();
  });
  view.onSubmit(async (form) => {
    const product = await invoke("add_product", { url: form.url.value });
    form.reset();
    notify(`Siguiendo a ${format.price(product.price_cents)}.`);
    await refresh();
  });
  await run(null, refresh);
}

async function detailScreen(id) {
  const [products, history] = await Promise.all([invoke("products"), invoke("history", { id })]);
  const product = products.find((candidate) => candidate.id === id);
  if (!product) throw "product not found";

  const view = show("#detail-screen");
  view.field("title").textContent = product.title;
  view.field("price").textContent = format.price(product.price_cents);
  describeCheck(view.field("status"), product);
  drawChart(view.find(".chart"), history, Math.max(Date.now() / 1000, history.at(-1).recorded_at));

  for (const point of history.toReversed()) {
    const row = view.find("tbody").insertRow();
    row.insertCell().textContent = format.dateTime(point.recorded_at);
    row.insertCell().textContent = format.price(point.price_cents);
  }
  view.on("open", () => openUrl(product.url));
  view.on("remove", async () => {
    if (!confirm("¿Dejar de seguir este producto? Se borrará su historial.")) return;
    await invoke("remove_product", { id });
    location.hash = "#/";
  });
}

// Screens live in the URL so that Android's back gesture works.
async function route() {
  const server = await invoke("server_address");
  if (!server) return connectScreen();

  const product = location.hash.match(/^#\/product\/(\d+)$/);
  if (!product) return listScreen(server);
  try {
    await detailScreen(Number(product[1]));
  } catch (reason) {
    notify(format.error(String(reason)));
    location.replace("#/");
  }
}

addEventListener("hashchange", route);
route();
