// Plays films that the browser can't open itself, such as MKV. The film is not changed: its picture
// and sound are put into a container that browsers know, piece by piece while it plays. Only what
// the browser can't decode at all, mostly Dolby sound, is encoded again.
import {
  ALL_FORMATS, AppendOnlyStreamTarget, CanvasSink, Conversion, EncodedPacketSink, Input, Mp4OutputFormat, Output, QUALITY_HIGH, UrlSource,
  canEncodeAudio, canEncodeVideo, type ConversionAudioOptions, type ConversionVideoOptions, type InputAudioTrack, type InputVideoTrack,
} from "mediabunny";

const AHEAD_S = 40;
const STEP_S = 4;
const KEEP_BEHIND_S = 30;

type Source = MediaSource & { handle?: unknown };
const Media = ((globalThis as { ManagedMediaSource?: typeof MediaSource }).ManagedMediaSource ?? globalThis.MediaSource) as typeof MediaSource | undefined;

const plays = (kind: "video" | "audio", codec: string | null) => !!codec && !!Media?.isTypeSupported(`${kind}/mp4; codecs="${codec}"`);

/** A picture from the beginning of a film, as an address. */
export async function frameOf(url: string): Promise<string | null> {
  const input = new Input({ source: new UrlSource(url), formats: ALL_FORMATS });
  try {
    const track = await input.getPrimaryVideoTrack();
    if (!track || !(await track.canDecode())) return null;
    const length = (await input.getDurationFromMetadata()) ?? 0;
    // Films often begin in black. One key frame is enough.
    const key = await new EncodedPacketSink(track).getKeyPacket((await input.getFirstTimestamp()) + length * 0.1);
    const shot = key && (await new CanvasSink(track, { width: 400 }).getCanvas(key.timestamp));
    if (!shot) return null;
    const canvas = shot.canvas;
    const blob = canvas instanceof HTMLCanvasElement ? await new Promise<Blob | null>((r) => canvas.toBlob(r, "image/webp", 0.8)) : await canvas.convertToBlob({ type: "image/webp", quality: 0.8 });
    return blob && URL.createObjectURL(blob);
  } finally {
    input.dispose();
  }
}

/** What a song says about itself. */
export async function tagsOf(url: string): Promise<{ title?: string; artist?: string; album?: string; picture?: Blob }> {
  const input = new Input({ source: new UrlSource(url), formats: ALL_FORMATS });
  try {
    const t = await input.getMetadataTags();
    const art = t.images?.find((i) => i.kind === "coverFront") ?? t.images?.[0];
    const picture = art && /^image\/(jpeg|png|webp|gif)$/.test(art.mimeType) ? new Blob([art.data as BlobPart], { type: art.mimeType }) : undefined;
    return { title: t.title, artist: t.artist, album: t.album, picture };
  } catch {
    return {};
  } finally {
    input.dispose();
  }
}

export class CannotPlay extends Error {}

export interface Plan {
  /** The browser can play the file as it is. */
  native: boolean;
  /** Something the visitor should know. */
  note: string | null;
  play(el: HTMLMediaElement): Promise<void>;
  stop(): void;
}

/** Looks into the file and decides how to play it. `container`: its type, when the browser opened the file itself. */
export async function plan(url: string, el: HTMLMediaElement, container: string | null): Promise<Plan> {
  const input = new Input({ source: new UrlSource(url, { getRetryDelay: (n) => (n < 4 ? 2 ** n / 2 : null) }), formats: ALL_FORMATS });
  try {
    const [video, audio] = [await input.getPrimaryVideoTrack(), await input.getPrimaryAudioTrack()];
    if (!video && !audio) throw new CannotPlay("nothing to play");
    const codecs = await Promise.all([video?.getCodecParameterString() ?? null, audio?.getCodecParameterString() ?? null]);
    const ok = [!video || plays("video", codecs[0]), !audio || plays("audio", codecs[1])];
    const all = codecs.filter(Boolean).join(", ");
    if (container && codecs.every((c, i) => c || ![video, audio][i]) && el.canPlayType(`${container}; codecs="${all}"`)) {
      input.dispose();
      return { native: true, note: null, play: async () => {}, stop: () => {} };
    }
    if (!Media) throw new CannotPlay("no media source");
    const pictures = video ? await videoOptions(video, ok[0]!) : undefined;
    const sound = audio ? await audioOptions(audio, ok[1]!) : undefined;
    if (video && !pictures) throw new CannotPlay(`no decoder for ${codecs[0]}`);
    if (!video && !sound) throw new CannotPlay(`no decoder for ${codecs[1]}`);
    const c = new Converter(input, el, video, pictures, sound);
    const note = audio && !sound ? "Your browser can't play the sound of this film. Download it to hear it." : null;
    return { native: false, note, play: () => c.start(), stop: () => c.stop() };
  } catch (e) {
    input.dispose();
    throw e;
  }
}

async function videoOptions(t: InputVideoTrack, ok: boolean): Promise<ConversionVideoOptions | undefined> {
  if (ok) return {};
  if (!(await t.canDecode()) || !(await canEncodeVideo("avc"))) return undefined;
  // Encoding has to keep up with playing.
  const height = Math.min(720, await t.getSquarePixelHeight());
  return { codec: "avc", height: height - (height % 2), forceTranscode: true, quality: QUALITY_HIGH };
}

async function audioOptions(t: InputAudioTrack, ok: boolean): Promise<ConversionAudioOptions | undefined> {
  if (ok) return {};
  const codec = await t.getCodec();
  if (codec === "ac3" || codec === "eac3") (await import("@mediabunny/ac3")).registerAc3Decoder();
  if (!(await t.canDecode())) return undefined;
  for (const [to, name] of [["aac", "mp4a.40.2"], ["opus", "opus"]] as const) {
    if (plays("audio", name) && (await canEncodeAudio(to))) {
      return { codec: to, numberOfChannels: 2, sampleRate: 48_000, forceTranscode: true, quality: QUALITY_HIGH };
    }
  }
  return undefined;
}

class Converter {
  #media: Source = new Media!();
  #buffer: SourceBuffer | null = null;
  #mime = "";
  /** Work for the buffer, one after the other. */
  #queue: Promise<void> = Promise.resolve();
  #run: Conversion | null = null;
  /** Raised with every jump, so the work of an old place stops. */
  #turn = 0;
  #seek: ReturnType<typeof setTimeout> | undefined;
  #url = "";
  #duration = 0;
  /** Recordings from TV do not begin at 0. */
  #base = 0;
  #wake = () => {};

  constructor(
    private input: Input,
    private el: HTMLMediaElement,
    private video: InputVideoTrack | null,
    private pictures: ConversionVideoOptions | undefined,
    private sound: ConversionAudioOptions | undefined,
  ) {}

  async start() {
    this.#base = Math.max(0, await this.input.getFirstTimestamp());
    this.#duration = ((await this.input.getDurationFromMetadata()) ?? (await this.input.computeDuration())) - this.#base;
    const opened = new Promise((r) => this.#media.addEventListener("sourceopen", r, { once: true }));
    this.el.disableRemotePlayback = true; // needed on iPhones
    this.#url = URL.createObjectURL(this.#media);
    this.el.src = this.#url;
    await opened;
    this.#media.duration = this.#duration;
    this.el.addEventListener("seeking", this.#onSeek);
    this.el.addEventListener("timeupdate", this.#onTime);
    await this.#from(0);
  }

  stop() {
    this.#turn++;
    clearTimeout(this.#seek);
    this.el.removeEventListener("seeking", this.#onSeek);
    this.el.removeEventListener("timeupdate", this.#onTime);
    void this.#run?.cancel().catch(() => {});
    this.#wake();
    this.input.dispose();
    URL.revokeObjectURL(this.#url);
  }

  #onTime = () => this.#wake();

  #onSeek = () => {
    clearTimeout(this.#seek);
    const t = this.el.currentTime;
    if (this.#has(t)) return this.#wake();
    // Dragging the bar asks for many places. Only the last one counts.
    this.#seek = setTimeout(() => void this.#from(t).catch((e) => this.#fail(e)), 200);
  };

  #fail(e: unknown) {
    console.error(e);
    if (this.#media.readyState === "open") this.#media.endOfStream("decode");
  }

  #has(t: number) {
    const b = this.#buffer?.buffered;
    for (let i = 0; b && i < b.length; i++) if (b.start(i) <= t + 0.05 && t < b.end(i) - 0.1) return true;
    return false;
  }

  /** Converts from `t` on, until the next jump. Returns when the first piece can be played. */
  async #from(t: number) {
    const turn = ++this.#turn;
    const old = this.#run;
    this.#run = null;
    this.#wake();
    await old?.cancel().catch(() => {});
    await this.#queue.catch(() => {});
    if (turn !== this.#turn) return;

    // Pictures can only start at a key frame.
    const key = this.video && t > 0 ? await new EncodedPacketSink(this.video).getKeyPacket(t + this.#base, { metadataOnly: true }) : null;
    const start = Math.max(0, this.video ? (key ? key.timestamp - this.#base : 0) : t);
    let ready!: () => void;
    const first = new Promise<void>((r) => (ready = r));
    const output = new Output({
      format: new Mp4OutputFormat({ fastStart: "fragmented", minimumFragmentDuration: 1 }),
      target: new AppendOnlyStreamTarget(
        new WritableStream<Uint8Array>({
          write: async (chunk) => {
            const mime = this.#mime || (await output.getMimeType());
            if (turn !== this.#turn) return;
            await this.#append(chunk.slice(), mime, start, turn);
            if (this.#has(Math.max(t, start + 0.01))) ready();
          },
        }),
      ),
    });
    const run = await Conversion.init({
      input: this.input,
      output,
      tracks: "primary",
      trim: { start: start + this.#base },
      video: this.pictures ?? { discard: true },
      audio: this.sound ?? { discard: true },
      tags: {},
      showWarnings: false,
    });
    if (turn !== this.#turn) return void run.cancel().catch(() => {});
    if (!run.isValid) throw new CannotPlay(run.discardedTracks.map((d) => d.reason).join());
    this.#run = run;
    this.#mime = "";

    const work = (async () => {
      let done = 0;
      const length = this.#duration - start;
      while (turn === this.#turn && run.state !== "done") {
        while (turn === this.#turn && start + done > this.el.currentTime + AHEAD_S) await new Promise<void>((r) => (this.#wake = r));
        if (turn !== this.#turn) return;
        done += STEP_S;
        await run.execute(done < length ? { until: done } : {});
      }
      await this.#queue;
      if (turn === this.#turn && this.#media.readyState === "open") this.#media.endOfStream();
      ready();
    })();
    work.catch((e) => turn === this.#turn && this.#fail(e));
    await Promise.race([first, work]);
  }

  #append(chunk: Uint8Array, mime: string, offset: number, turn: number): Promise<void> {
    const todo = async () => {
      if (turn !== this.#turn) return;
      if (!this.#mime) {
        // The first piece of a new place.
        this.#mime = mime;
        if (!this.#buffer) this.#buffer = this.#media.addSourceBuffer(mime);
        else {
          this.#buffer.abort();
          this.#buffer.changeType(mime);
        }
        this.#buffer.timestampOffset = offset;
      }
      for (let attempt = 0; ; attempt++) {
        try {
          return await this.#do((b) => b.appendBuffer(chunk as BufferSource));
        } catch (e) {
          if (!(e instanceof DOMException && e.name === "QuotaExceededError") || attempt > 30) throw e;
          // The memory for films is full: drop what was seen, then wait until more was played.
          const seen = this.el.currentTime - (attempt ? 3 : KEEP_BEHIND_S);
          if (seen > 0) await this.#do((b) => b.remove(0, seen));
          await new Promise((r) => setTimeout(r, attempt * 500));
        }
        if (turn !== this.#turn) return;
      }
    };
    const next = this.#queue.catch(() => {}).then(todo);
    this.#queue = next;
    return next;
  }

  #do(f: (b: SourceBuffer) => void): Promise<void> {
    const b = this.#buffer!;
    return new Promise((ok, no) => {
      const end = () => {
        b.removeEventListener("updateend", end);
        b.removeEventListener("error", bad);
        ok();
      };
      const bad = () => {
        b.removeEventListener("updateend", end);
        no(new CannotPlay("the browser refused the film"));
      };
      b.addEventListener("updateend", end);
      b.addEventListener("error", bad);
      try {
        f(b);
      } catch (e) {
        b.removeEventListener("updateend", end);
        b.removeEventListener("error", bad);
        no(e);
      }
    });
  }
}
