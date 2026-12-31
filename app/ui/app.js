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

/** Shows a failure and, if the session is over, the login screen. */
async function report(reason) {
  notify(format.error(String(reason)));
  if (reason === "the session is over") await route();
}

/** Runs a task with its button disabled, and reports any failure. */
async function run(button, task) {
  if (button) button.disabled = true;
  try {
    await task();
  } catch (reason) {
    await report(reason);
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

/** Warns that the price shown is from before the checks began to fail. */
function staleness({ failing_since: since }) {
  // Servers before v0.2.1 do not tell.
  return since ? ` · Sin precio nuevo desde el ${format.dateTime(since)}` : "";
}

/** Returns whether the user went ahead. */
async function removeProduct(product) {
  const question = `¿Eliminar «${product.title}» de tu lista? Si nadie más lo sigue, se borrará su historial.`;
  if (!confirm(question)) return false;
  await invoke("remove_product", { id: product.id });
  return true;
}

function describeCheck(node, product) {
  const failed = product.last_error !== null;
  node.classList.toggle("failed", failed);
  node.textContent = failed
    ? `${format.store(product.store)} · ${format.error(product.last_error)}${staleness(product)}`
    : `${format.store(product.store)} · Revisado el ${format.dateTime(product.checked_at)}`;
}

function checkRepeated(form) {
  if (form.password.value !== form.repeated.value) throw "the passwords do not match";
}

function loginScreen(address = "") {
  const view = show("#login-screen");
  const form = view.find("form");
  form.address.value = address;

  /** Moves on to creating the administrator if the server is new. */
  async function offerSetup() {
    const address = form.address.value;
    const needed = await invoke("needs_setup", { address });
    if (needed && form.isConnected) setupScreen(address);
    return needed;
  }
  // Without waiting for the rest of the form. If it fails, logging in will say why.
  form.address.addEventListener("change", () => offerSetup().catch(() => {}));
  view.onSubmit(async () => {
    if (await offerSetup()) return;
    const password = form.password.value;
    await invoke("log_in", {
      address: form.address.value,
      username: form.username.value,
      password,
    });
    await enter(password);
  });
}

function setupScreen(address) {
  const view = show("#setup-screen");
  view.field("server").textContent = address;
  view.on("back", () => loginScreen(address));
  view.onSubmit(async (form) => {
    checkRepeated(form);
    await invoke("set_up", {
      address,
      username: form.username.value,
      password: form.password.value,
    });
    await enter();
  });
}

/** Goes to the first screen after logging in, whatever was open before. */
async function enter(password) {
  history.replaceState(null, "", "#/");
  await route(password);
}

function passwordScreen(user, current = "") {
  const view = show("#password-screen");
  view.find("header").hidden = user.must_change_password;
  view.field("reason").hidden = !user.must_change_password;
  view.find("form").current.value = current;
  view.onSubmit(async (form) => {
    checkRepeated(form);
    await invoke("change_password", { current: form.current.value, new: form.password.value });
    notify("Contraseña cambiada.");
    await enter();
  });
}

async function usersScreen() {
  const view = show("#users-screen");

  function reveal(name, password) {
    view.field("name").textContent = name;
    view.field("password").textContent = password;
    view.find(".secret").hidden = false;
    view.find(".secret").scrollIntoView({ block: "center" });
  }

  function userRow(user) {
    const row = document.querySelector("#user-row").content.cloneNode(true);
    const state = user.must_change_password ? "Aún no ha elegido su contraseña" : "Con acceso";
    row.querySelector(".name").textContent = user.name;
    row.querySelector(".detail").textContent = user.is_admin
      ? "Administrador"
      : user.active ? state : "Sin acceso";
    if (user.is_admin) {
      row.querySelector(".actions").remove();
      return row;
    }
    const on = (action, task) => {
      const button = row.querySelector(`[data-action="${action}"]`);
      button.addEventListener("click", () => run(button, task));
      return button;
    };
    on("reset", async () => {
      if (!confirm(`¿Dar otra contraseña a ${user.name}? Se cerrarán sus sesiones.`)) return;
      reveal(user.name, await invoke("reset_password", { id: user.id }));
      await refresh();
    });
    on("access", async () => {
      await invoke("set_access", { id: user.id, active: !user.active });
      await refresh();
    }).textContent = user.active ? "Quitar acceso" : "Dar acceso";
    on("remove", async () => {
      if (!confirm(`¿Borrar a ${user.name} y su lista de productos?`)) return;
      await invoke("remove_user", { id: user.id });
      await refresh();
    });
    return row;
  }

  async function refresh() {
    const users = await invoke("users");
    view.find(".users")?.replaceChildren(...users.map(userRow));
  }
  view.onSubmit(async (form) => {
    const { user, password } = await invoke("create_user", { username: form.username.value });
    form.reset();
    reveal(user.name, password);
    await refresh();
  });
  await run(null, refresh);
}

function productRow(product, refresh) {
  const row = document.querySelector("#product-row").content.cloneNode(true);
  row.querySelector("a").href = `#/product/${product.id}`;
  row.querySelector(".title").textContent = product.title;
  row.querySelector(".price").textContent = format.price(product.price_cents);
  describeCheck(row.querySelector(".detail"), product);
  const remove = row.querySelector("button");
  remove.setAttribute("aria-label", `Eliminar ${product.title}`);
  remove.addEventListener("click", () =>
    run(remove, async () => {
      if (await removeProduct(product)) await refresh();
    }),
  );
  return row;
}

async function listScreen({ address, user }) {
  const view = show("#list-screen");
  view.field("account").textContent = `${user.name} · ${new URL(address).host}`;
  view.field("users").hidden = !user.is_admin;

  async function refresh() {
    const products = await invoke("products");
    const list = view.find(".products");
    // The user may have moved to another screen in the meantime.
    if (!list) return;
    list.replaceChildren(...products.map((product) => productRow(product, refresh)));
    view.find(".empty").hidden = products.length > 0;
  }
  view.on("refresh", refresh);
  view.on("logout", async () => {
    if (!confirm("¿Cerrar la sesión? Dejarás de recibir avisos en este móvil.")) return;
    await invoke("log_out");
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
  const [products, prices] = await Promise.all([invoke("products"), invoke("history", { id })]);
  const product = products.find((candidate) => candidate.id === id);
  if (!product) throw "product not found";

  const view = show("#detail-screen");
  view.field("title").textContent = product.title;
  view.field("price").textContent = format.price(product.price_cents);
  describeCheck(view.field("status"), product);
  drawChart(view.find(".chart"), prices, Math.max(Date.now() / 1000, prices.at(-1).recorded_at));

  for (const point of prices.toReversed()) {
    const row = view.find("tbody").insertRow();
    row.insertCell().textContent = format.dateTime(point.recorded_at);
    row.insertCell().textContent = format.price(point.price_cents);
  }
  view.on("open", () => openUrl(product.url));
  view.on("remove", async () => {
    if (await removeProduct(product)) location.hash = "#/";
  });
}

// Screens live in the URL so that Android's back gesture works.
async function route(password) {
  const status = await invoke("status");
  if (!status?.user) return loginScreen(status?.address);
  const { user } = status;
  if (user.must_change_password) return passwordScreen(user, password);
  if (location.hash === "#/password") return passwordScreen(user);
  if (location.hash === "#/users" && user.is_admin) return usersScreen();

  const product = location.hash.match(/^#\/product\/(\d+)$/);
  if (!product) return listScreen(status);
  try {
    await detailScreen(Number(product[1]));
  } catch (reason) {
    history.replaceState(null, "", "#/");
    await report(reason);
    if (reason !== "the session is over") await route();
  }
}

addEventListener("hashchange", () => route());
route();
