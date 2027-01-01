/** Types a browser may show on this address. Everything else is only ever downloaded. */
const TYPES: Record<string, string> = {
  mp4: "video/mp4", m4v: "video/mp4", webm: "video/webm", mov: "video/quicktime", mkv: "video/x-matroska", avi: "video/x-msvideo",
  ts: "video/mp2t", m2ts: "video/mp2t", mts: "video/mp2t", wmv: "video/x-ms-wmv", flv: "video/x-flv", "3gp": "video/3gpp", mpg: "video/mpeg", mpeg: "video/mpeg", ogv: "video/ogg",
  mp3: "audio/mpeg", m4a: "audio/mp4", aac: "audio/aac", wav: "audio/wav", flac: "audio/flac", ogg: "audio/ogg", oga: "audio/ogg", opus: "audio/ogg",
  jpg: "image/jpeg", jpeg: "image/jpeg", png: "image/png", gif: "image/gif", webp: "image/webp", avif: "image/avif", bmp: "image/bmp", ico: "image/x-icon",
  pdf: "application/pdf",
};
const TEXT = /\.(txt|md|csv|tsv|log|json|xml|ya?ml|ini|cfg|toml|srt|vtt|js|ts|tsx|jsx|css|html?|py|rs|go|java|c|h|cpp|cs|sh|ps1|bat|sql)$/i;

export const typeOf = (name: string): string => {
  const ext = name.slice(name.lastIndexOf(".") + 1).toLowerCase();
  // Code and web pages are text here, never something that runs.
  return (Object.hasOwn(TYPES, ext) && TYPES[ext]) || (TEXT.test(name) ? "text/plain; charset=utf-8" : "application/octet-stream");
};

export const baseName = (path: string) => path.slice(path.lastIndexOf("/") + 1);
