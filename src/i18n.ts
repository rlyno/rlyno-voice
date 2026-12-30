import { EN } from "./en";

/**
 * Teks aplikasi ditulis dalam bahasa Indonesia, dan teks itu sekaligus menjadi kunci terjemahannya.
 * Kunci boleh berisi `{0}`; pada nilainya, `{0!}` berarti isinya ikut diterjemahkan (mis. pesan mesin).
 * Dengan begitu pesan dari Rust bisa diterjemahkan tanpa kode galat terpisah.
 */
export type Lang = "id" | "en";
const KEY = "rv-lang";

let lang: Lang = "id";
const listeners: (() => void)[] = [];
const staticText = new Map<Text, string>();
const ATTRIBUTES = ["aria-label", "title", "placeholder"] as const;

const templates = Object.entries(EN)
  .filter(([key]) => /\{0!?\}/.test(key))
  .map(([key, value]) => {
    const order: number[] = [];
    const source = key
      .split(/(\{\d!?\})/)
      .map((piece) => {
        const slot = /^\{(\d)!?\}$/.exec(piece);
        if (!slot) return piece.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
        order.push(Number(slot[1]));
        return "([\\s\\S]+?)";
      })
      .join("");
    return { pattern: new RegExp(`^${source}$`), order, value, weight: key.length };
  })
  // Kunci yang paling spesifik dicoba lebih dulu.
  .sort((a, b) => b.weight - a.weight);

export function translate(text: string, target: Lang): string {
  if (target === "id" || !text) return text;
  const exact = EN[text];
  if (exact !== undefined) return exact;
  for (const { pattern, order, value } of templates) {
    const match = pattern.exec(text);
    if (!match) continue;
    return value.replace(/\{(\d)(!?)\}/g, (_, slot: string, deep: string) => {
      const part = match[order.indexOf(Number(slot)) + 1] ?? "";
      return deep ? translate(part, target) : part;
    });
  }
  return text;
}

export const t = (text: string): string => translate(text, lang);
export const getLang = (): Lang => lang;
export const onLangChange = (listener: () => void): number => listeners.push(listener);

export const formatNumber = (value: number, digits = 0): string =>
  value.toLocaleString(lang === "id" ? "id-ID" : "en-US", { minimumFractionDigits: digits, maximumFractionDigits: digits });

/** Mengisi teks antarmuka. Teks aslinya diingat supaya bisa ikut berganti bahasa. */
export function say(node: HTMLElement, text: string): void {
  node.dataset.t = text;
  node.textContent = t(text);
}

/** Seperti `say`, untuk aria-label. */
export function label(node: Element, text: string): void {
  if (node.getAttribute("data-t-aria-label") === text) return;
  node.setAttribute("data-t-aria-label", text);
  node.setAttribute("aria-label", t(text));
}

export function hint(node: Element, text: string): void {
  node.setAttribute("data-t-title", text);
  node.setAttribute("title", t(text));
}

function collectStatic(): void {
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  while (walker.nextNode()) {
    const node = walker.currentNode as Text;
    const text = node.data.replace(/\s+/g, " ").trim();
    if (/[A-Za-z]/.test(text) && !node.parentElement?.closest("script, style, [data-t], [translate=no]")) {
      staticText.set(node, text);
    }
  }
  for (const attr of ATTRIBUTES) {
    for (const node of document.querySelectorAll(`[${attr}]:not([data-t-${attr}])`)) {
      node.setAttribute(`data-t-${attr}`, node.getAttribute(attr)!);
    }
  }
}

function refresh(): void {
  document.documentElement.lang = lang;
  for (const [node, text] of staticText) {
    if (!node.isConnected) {
      staticText.delete(node);
      continue;
    }
    // Spasi di tepi dipertahankan: teks bisa bersebelahan dengan elemen lain.
    node.data = `${/^\s/.test(node.data) ? " " : ""}${t(text)}${/\s$/.test(node.data) ? " " : ""}`;
  }
  for (const node of document.querySelectorAll<HTMLElement>("[data-t]")) node.textContent = t(node.dataset.t!);
  for (const attr of ATTRIBUTES) {
    for (const node of document.querySelectorAll(`[data-t-${attr}]`)) {
      node.setAttribute(attr, t(node.getAttribute(`data-t-${attr}`)!));
    }
  }
}

export function setLang(next: Lang): void {
  lang = next;
  try {
    localStorage.setItem(KEY, next);
  } catch {
    /* penyimpanan tidak tersedia */
  }
  refresh();
  listeners.forEach((run) => run());
}

export function initLang(): void {
  try {
    lang = localStorage.getItem(KEY) === "en" ? "en" : "id";
  } catch {
    /* penyimpanan tidak tersedia */
  }
  collectStatic();
  refresh();
  for (const input of document.querySelectorAll<HTMLInputElement>('input[name="ui-lang"]')) {
    input.checked = input.value === lang;
    input.addEventListener("change", () => setLang(input.value as Lang));
  }
}
