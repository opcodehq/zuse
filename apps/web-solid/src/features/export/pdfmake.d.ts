// pdfmake ships no types for its browser build; this is the part the export calls.
declare module "pdfmake/build/pdfmake.js" {
  const pdfMake: {
    addFontContainer(container: unknown): void;
    addVirtualFileSystem(files: Record<string, { data: string; encoding: "base64" }>): void;
    addFonts(fonts: Record<string, Record<"normal" | "bold" | "italics" | "bolditalics", string>>): void;
    createPdf(document: unknown): { getBlob(): Promise<Blob> };
  };
  export default pdfMake;
}

declare module "pdfmake/build/fonts/Roboto.js" {
  const container: unknown;
  export default container;
}

declare module "pdfmake/build/standard-fonts/Courier.js" {
  const container: unknown;
  export default container;
}
