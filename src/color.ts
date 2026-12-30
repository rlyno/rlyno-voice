/** Resolve a CSS color token to a canvas-safe rgb() string (canvas can't parse light-dark()). */
const colorProbe = document.createElement("span");
colorProbe.style.display = "none";
document.body.appendChild(colorProbe);

export function resolveColor(token: string, fallback: string): string {
  colorProbe.style.color = fallback;
  colorProbe.style.color = `var(${token}, ${fallback})`;
  return getComputedStyle(colorProbe).color || fallback;
}
