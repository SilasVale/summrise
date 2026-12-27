/**
 * Copy text from the local page. Uses the async clipboard API when the browser grants it, then a
 * hidden textarea + execCommand fallback for contexts where the clipboard API is unavailable
 * (older WebViews, permission denial). Never throws: returns whether the copy was acknowledged.
 */
export async function copyText(text: string): Promise<boolean> {
  if (typeof navigator !== "undefined" && navigator.clipboard !== undefined && typeof navigator.clipboard.writeText === "function") {
    try {
      await navigator.clipboard.writeText(text);
      return true;
    } catch {
      /* fall through to the DOM fallback */
    }
  }
  try {
    if (typeof document === "undefined") return false;
    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "true");
    area.style.position = "fixed";
    area.style.left = "-9999px";
    area.style.top = "0";
    document.body.appendChild(area);
    area.select();
    const copied = typeof document.execCommand === "function" ? document.execCommand("copy") : false;
    document.body.removeChild(area);
    return copied;
  } catch {
    return false;
  }
}
