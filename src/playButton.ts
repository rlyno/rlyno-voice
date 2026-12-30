import { label } from "./i18n";

const PLAY = "M7 4.5v15l12-7.5z";
const PAUSE = "M7 5h3.500v14H7zM13.500 5H17v14h-3.500z";

/** Bentuk ikut menunjukkan keadaan (M3 Expressive): lingkaran saat jeda, kotak membulat saat memutar. */
export function showPlaying(button: HTMLButtonElement, playing: boolean, what: string): void {
  button.classList.toggle("playing", playing);
  button.querySelector("path")!.setAttribute("d", playing ? PAUSE : PLAY);
  label(button, `${playing ? "Jeda" : "Putar"} ${what}`.trim());
}
