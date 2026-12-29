/** Shows the video of the simulator, which is H.264 in Annex B format. */

/** What is in a picture: whether it can be shown without the ones before, and its codec. */
export function inspect(data: Uint8Array): { key: boolean; codec?: string } {
  let codec: string | undefined;
  for (let i = 0; i + 3 < data.length; i++) {
    if (data[i] !== 0 || data[i + 1] !== 0 || data[i + 2] !== 1) continue;
    const unit = data[i + 3] & 0x1f;
    if (unit === 7 && i + 6 < data.length) {
      const profile = [...data.subarray(i + 4, i + 7)];
      codec = `avc1.${profile.map((byte) => byte.toString(16).padStart(2, '0')).join('')}`;
    }
    // The picture itself comes after everything that describes it.
    if (unit === 5) return { key: true, codec };
    if (unit === 1) return { key: false, codec };
    i += 3;
  }
  return { key: false, codec };
}

export class Video {
  private decoder: VideoDecoder | undefined;
  private codec: string | undefined;
  private time = 0;

  constructor(
    private readonly show: (picture: VideoFrame) => void,
    /** It cannot continue, and needs the video from the beginning. */
    private readonly failed: (error: string) => void,
  ) {}

  decode(data: Uint8Array): void {
    const { key, codec } = inspect(data);
    if (key && codec && (codec !== this.codec || this.decoder?.state !== 'configured')) {
      this.start(codec);
    }
    // What comes before the first whole picture cannot be shown.
    if (!this.decoder || (!key && this.time === 0)) return;
    this.time += 1;
    try {
      this.decoder.decode(
        new EncodedVideoChunk({ type: key ? 'key' : 'delta', timestamp: this.time, data }),
      );
    } catch (error) {
      this.fail(String(error));
    }
  }

  private start(codec: string): void {
    this.stop();
    this.codec = codec;
    const decoder = new VideoDecoder({
      output: (picture) => {
        if (this.decoder === decoder) this.show(picture);
        picture.close();
      },
      error: (error) => {
        if (this.decoder === decoder) this.fail(error.message);
      },
    });
    decoder.configure({ codec, optimizeForLatency: true });
    this.decoder = decoder;
  }

  private fail(error: string): void {
    this.stop();
    this.failed(error);
  }

  private stop(): void {
    if (this.decoder && this.decoder.state !== 'closed') this.decoder.close();
    this.decoder = undefined;
    this.time = 0;
  }
}
