import { hint, label } from "./i18n";

/** Kerangka jendela: bilah kiri yang bisa diciutkan dan dialog Pengaturan. */
const shell = document.querySelector<HTMLElement>(".app-shell")!;
const toggle = document.querySelector<HTMLButtonElement>("#sidebar-toggle")!;
const settings = document.querySelector<HTMLDialogElement>("#settings-dialog")!;
const KEY = "rv-sidebar";

export const isSettingsOpen = (): boolean => settings.open;

function setCollapsed(collapsed: boolean): void {
  shell.classList.toggle("collapsed", collapsed);
  const text = collapsed ? "Lebarkan bilah kiri" : "Ciutkan bilah kiri";
  toggle.setAttribute("aria-expanded", String(!collapsed));
  label(toggle, text);
  hint(toggle, text);
  // Kanvas gelombang digambar menurut lebarnya.
  window.dispatchEvent(new Event("resize"));
}

export function initShell(): void {
  // Sebelum pengguna memilih, lebar jendela yang menentukan.
  let collapsed = window.innerWidth < 1200;
  try {
    const saved = localStorage.getItem(KEY);
    if (saved) collapsed = saved === "collapsed";
  } catch {
    /* penyimpanan tidak tersedia */
  }
  setCollapsed(collapsed);
  toggle.addEventListener("click", () => {
    const next = !shell.classList.contains("collapsed");
    setCollapsed(next);
    try {
      localStorage.setItem(KEY, next ? "collapsed" : "open");
    } catch {
      /* penyimpanan tidak tersedia */
    }
  });
  document.querySelector("#open-settings-btn")!.addEventListener("click", () => settings.showModal());
}
