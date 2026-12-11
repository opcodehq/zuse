/** Hand a blob to the browser as a download. */
export function saveBlob(name: string, blob: Blob) {
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  document.body.append(link);
  try {
    link.click();
  } finally {
    link.remove();
    // The browser starts the download on click; the URL only has to outlive that.
    window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
  }
}
