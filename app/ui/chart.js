import { date, price } from "./format.js";

const HEIGHT = 180;
const MARGIN = { top: 12, bottom: 24 };

function element(name, attributes, text) {
  const node = document.createElementNS("http://www.w3.org/2000/svg", name);
  for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, value);
  if (text) node.textContent = text;
  return node;
}

/**
 * Draws prices as steps, because a price holds until the next change.
 * Periods out of stock are left as gaps.
 */
export function drawChart(figure, history, now) {
  const prices = history.map((point) => point.price_cents).filter((cents) => cents !== null);
  if (prices.length === 0) return;

  const width = figure.clientWidth;
  const low = Math.min(...prices);
  const high = Math.max(...prices);
  // The scale does not start at zero: small changes are the point of the chart.
  const padding = (high - low) * 0.15 || high * 0.05;
  const start = history[0].recorded_at;
  const span = Math.max(now - start, 1);
  const x = (time) => ((time - start) / span) * width;
  const y = (cents) =>
    MARGIN.top +
    ((high + padding - cents) / (high - low + 2 * padding)) * (HEIGHT - MARGIN.top - MARGIN.bottom);

  const svg = element("svg", {
    viewBox: `0 0 ${width} ${HEIGHT}`,
    height: HEIGHT,
    role: "img",
    "aria-label": `Precio entre ${price(low)} y ${price(high)} desde el ${date(start)}`,
  });

  for (const cents of new Set([high, low])) {
    svg.append(
      element("line", { class: "grid", x1: 0, x2: width, y1: y(cents), y2: y(cents) }),
      element("text", { x: 0, y: cents === high ? y(cents) - 4 : y(cents) + 14 }, price(cents)),
    );
  }
  svg.append(
    element("text", { x: 0, y: HEIGHT - 4 }, date(start)),
    element("text", { x: width, y: HEIGHT - 4, "text-anchor": "end" }, "Hoy"),
  );

  let path = "";
  history.forEach(({ price_cents: cents, recorded_at: time }, i) => {
    if (cents === null) return;
    const connected = i > 0 && history[i - 1].price_cents !== null;
    const end = history[i + 1]?.recorded_at ?? now;
    path += `${connected ? "L" : "M"}${x(time)} ${y(cents)}L${x(end)} ${y(cents)}`;
  });
  svg.append(element("path", { class: "series", d: path }));

  const cursor = element("line", { class: "cursor", y1: MARGIN.top, y2: HEIGHT - MARGIN.bottom });
  const dot = element("circle", { class: "dot", r: 5 });
  const readout = document.createElement("output");

  function inspect(time) {
    const point = history.findLast((candidate) => candidate.recorded_at <= time) ?? history[0];
    cursor.setAttribute("x1", x(time));
    cursor.setAttribute("x2", x(time));
    dot.setAttribute("visibility", point.price_cents === null ? "hidden" : "visible");
    if (point.price_cents !== null) {
      dot.setAttribute("cx", x(time));
      dot.setAttribute("cy", y(point.price_cents));
    }
    svg.append(cursor, dot);
    readout.textContent = `${date(time)}: ${price(point.price_cents)}`;
  }
  function followPointer(event) {
    const box = svg.getBoundingClientRect();
    const ratio = (event.clientX - box.left) / box.width;
    inspect(start + Math.min(Math.max(ratio, 0), 1) * span);
  }
  svg.addEventListener("pointerdown", followPointer);
  svg.addEventListener("pointermove", followPointer);
  readout.textContent = "Toca la gráfica para ver el precio de cada día.";

  figure.replaceChildren(svg, readout);
}
