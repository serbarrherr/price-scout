const euros = new Intl.NumberFormat("es-ES", { style: "currency", currency: "EUR" });
const day = new Intl.DateTimeFormat("es-ES", { day: "numeric", month: "short", year: "numeric" });
const moment = new Intl.DateTimeFormat("es-ES", { dateStyle: "medium", timeStyle: "short" });

export const price = (cents) => (cents === null ? "Agotado" : euros.format(cents / 100));
export const date = (seconds) => day.format(seconds * 1000);
export const dateTime = (seconds) => moment.format(seconds * 1000);

const stores = { amazon: "Amazon", ldlc: "LDLC", mediamarkt: "MediaMarkt", neobyte: "Neobyte" };
export const store = (id) => stores[id] ?? id;

// Known messages from the server and the client crate.
const errors = {
  "the address is not valid": "La dirección no es válida.",
  "the address must start with https://": "La dirección debe empezar por https://.",
  "wrong token": "El token no es correcto.",
  "unexpected answer: is this a Price Scout server?": "Esa dirección no responde como un servidor de Price Scout.",
  "could not reach the server": "No se pudo conectar con el servidor. Comprueba que Tailscale está activo.",
  "malformed URL": "El enlace no es válido.",
  "only plain https URLs are accepted": "El enlace debe empezar por https://.",
  "product not found": "Ese producto ya no está en el servidor.",
  "store not supported": "Esa tienda no es compatible.",
  "URL does not point to a product": "El enlace no es de un producto.",
  "the store refused the request": "La tienda rechazó la consulta. Prueba más tarde.",
  "the store asked for human verification": "La tienda rechazó la consulta. Prueba más tarde.",
  "skipped: the store is refusing requests": "La tienda está rechazando consultas.",
  "the product page no longer exists": "La página del producto ya no existe.",
  "the page takes too long to process": "No se pudo leer esa página.",
  "the page could not be processed": "No se pudo leer esa página.",
  "could not reach the store": "El servidor no pudo conectar con la tienda.",
  "no product found in the page": "No se encontró ningún producto en esa página.",
  "product found, but its price could not be located": "No se pudo leer el precio en la página.",
};
export const error = (reason) => errors[reason] ?? `Algo ha fallado: ${reason}`;
