// Image bytes as the `data:` URLs the HTML and PDF exports embed.

const PDF_NATIVE = new Set(["image/png", "image/jpeg"]);
/** A larger side is scaled down, so a photo does not make a PDF of many megabytes. */
const PDF_MAX_SIDE = 2000;

function readAsDataUrl(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error ?? new Error("The image could not be read."));
    reader.readAsDataURL(blob);
  });
}

export const dataUrl = (bytes: Uint8Array, mime: string) => readAsDataUrl(new Blob([bytes as BlobPart], { type: mime }));

/** A PNG or JPEG URL pdfmake accepts, or null when the image cannot be drawn (SVG, or a type the browser cannot decode). */
export async function pdfImageUrl(bytes: Uint8Array, mime: string): Promise<string | null> {
  if (PDF_NATIVE.has(mime)) return await dataUrl(bytes, mime);
  if (mime === "image/svg+xml") return null;
  try {
    const bitmap = await createImageBitmap(new Blob([bytes as BlobPart], { type: mime }));
    const scale = Math.min(1, PDF_MAX_SIDE / Math.max(bitmap.width, bitmap.height));
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(bitmap.width * scale));
    canvas.height = Math.max(1, Math.round(bitmap.height * scale));
    canvas.getContext("2d")?.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    bitmap.close();
    return canvas.toDataURL("image/png");
  } catch {
    return null;
  }
}
