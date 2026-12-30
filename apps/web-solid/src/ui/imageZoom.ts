// Where a zoomable image sits in its viewport, as desktop's `Geometry` (crates/ui/src/image_viewer.rs).
export interface Size { width: number; height: number }
export interface Point { x: number; y: number }
/** `pan` moves the image's centre from the viewport's. While `fitted`, the image follows the viewport's size. */
export interface Zoom { scale: number; pan: Point; fitted: boolean }

const MAX_SCALE = 32;
const MIN_SCALE = 0.1;
const CENTRED: Point = { x: 0, y: 0 };

/** Never enlarges a small image. */
export const fitScale = (image: Size, view: Size) => Math.min(view.width / image.width, view.height / image.height, 1);
export const fit = (image: Size, view: Size): Zoom => ({ scale: fitScale(image, view), pan: CENTRED, fitted: true });

/** Zoomed in, the image stops at its edges. */
export function panTo(zoom: Zoom, pan: Point, image: Size, view: Size): Zoom {
  const x = Math.max(0, (image.width * zoom.scale - view.width) / 2);
  const y = Math.max(0, (image.height * zoom.scale - view.height) / 2);
  return { ...zoom, pan: { x: Math.min(x, Math.max(-x, pan.x)), y: Math.min(y, Math.max(-y, pan.y)) } };
}

/** Zoom to `scale`, keeping the pixel under `anchor` (from the viewport's centre) in place. */
export function zoomTo(zoom: Zoom, scale: number, anchor: Point, image: Size, view: Size): Zoom {
  const next = Math.min(MAX_SCALE, Math.max(Math.min(MIN_SCALE, fitScale(image, view)), scale));
  const ratio = next / zoom.scale;
  const pan = { x: anchor.x - (anchor.x - zoom.pan.x) * ratio, y: anchor.y - (anchor.y - zoom.pan.y) * ratio };
  return panTo({ scale: next, pan, fitted: false }, pan, image, view);
}
