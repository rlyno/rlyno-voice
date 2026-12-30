/** Perpindahan halaman lewat bilah kiri. Halaman mendaftar sendiri lewat `onTabChange`. */
export type Tab = "clean" | "voice" | "tidy";

const KEY = "rv-tab";
const nav = document.getElementById("side-nav")!;
const listeners: ((tab: Tab) => void)[] = [];
let current: Tab = "clean";

export const currentTab = (): Tab => current;
export const onTabChange = (listener: (tab: Tab) => void): number => listeners.push(listener);

export function savedTab(): string {
  try {
    return localStorage.getItem(KEY) ?? "";
  } catch {
    return "";
  }
}

const buttons = (): HTMLButtonElement[] =>
  Array.from(nav.querySelectorAll<HTMLButtonElement>('[role="tab"]')).filter((b) => !b.hidden);
const tabOf = (button: HTMLElement): Tab => button.id.replace("tab-", "") as Tab;

export function selectTab(tab: Tab): void {
  current = tab;
  try {
    localStorage.setItem(KEY, tab);
  } catch {
    /* penyimpanan tidak tersedia */
  }
  for (const node of document.querySelectorAll<HTMLElement>("[data-tab]")) node.hidden = node.dataset.tab !== tab;
  for (const button of buttons()) {
    const on = tabOf(button) === tab;
    button.setAttribute("aria-selected", String(on));
    button.tabIndex = on ? 0 : -1;
  }
  // Banner pembaruan ikut ke tab yang sedang terlihat.
  document.getElementById(`panel-${tab}`)!.prepend(document.getElementById("update-banner")!);
  listeners.forEach((run) => run(tab));
  // Gelombang suara digambar menurut ukuran kanvas, yang nol selama tabnya tersembunyi.
  window.dispatchEvent(new Event("resize"));
}

export function initTabs(): void {
  nav.addEventListener("click", (ev) => {
    const button = (ev.target as HTMLElement).closest<HTMLButtonElement>('[role="tab"]');
    if (button) selectTab(tabOf(button));
  });
  nav.addEventListener("keydown", (ev) => {
    const step = { ArrowUp: -1, ArrowDown: 1 }[ev.key];
    if (!step) return;
    ev.preventDefault();
    const all = buttons();
    const next = all[(all.findIndex((b) => tabOf(b) === current) + step + all.length) % all.length];
    selectTab(tabOf(next));
    next.focus();
  });
}
