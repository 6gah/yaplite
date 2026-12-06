// The call's sound on the audio thread: "yl-rec" turns the microphone into
// 20 ms frames of mono at 48 kHz for the page to send, and "yl-play" plays the
// call's 48 kHz stereo with a small buffer. Both convert from and to the sound
// card's own rate, along a line between samples.
const RATE = 48000;
const FRAME = 960;
class Rec extends AudioWorkletProcessor {
  constructor() {
    super();
    this.buf = new Float32Array(FRAME);
    this.n = 0;
    // where the next 48 kHz sample falls, in samples of this block (from -1)
    this.pos = 0;
    this.last = 0;
    this.step = sampleRate / RATE;
  }
  process(inputs) {
    const ch = inputs[0] && inputs[0][0];
    if (!ch || !ch.length) return true;
    let p = this.pos;
    const end = ch.length - 1;
    while (p <= end) {
      const i = Math.floor(p), f = p - i;
      const a = i < 0 ? this.last : ch[i], b = i < end ? ch[i + 1] : a;
      this.buf[this.n++] = a + (b - a) * f;
      if (this.n === FRAME) {
        this.port.postMessage(this.buf, [this.buf.buffer]);
        this.buf = new Float32Array(FRAME);
        this.n = 0;
      }
      p += this.step;
    }
    this.pos = p - ch.length;
    this.last = ch[end];
    return true;
  }
}
// a ring of about 680 ms; it starts playing once 60 ms wait, and drops back
// to 100 ms when more than 300 ms pile up, so a stall never becomes delay
const N = 1 << 15, M = N - 1;
class Play extends AudioWorkletProcessor {
  constructor() {
    super();
    this.L = new Float32Array(N);
    this.R = new Float32Array(N);
    this.w = 0;
    this.r = 0;
    this.on = false;
    this.step = RATE / sampleRate;
    this.port.onmessage = (e) => {
      const [l, r] = e.data;
      for (let k = 0; k < l.length; k++) { this.L[this.w & M] = l[k]; this.R[this.w & M] = r[k]; this.w++; }
      if (this.w - this.r > RATE * 0.3) this.r = this.w - RATE * 0.1;
    };
  }
  process(_, outputs) {
    const L = outputs[0][0], R = outputs[0][1] || L;
    if (!this.on && this.w - this.r < RATE * 0.06) return true;
    this.on = true;
    for (let k = 0; k < L.length; k++) {
      if (this.w - this.r < 2) { this.on = false; L[k] = R[k] = 0; continue; }
      const i = Math.floor(this.r), f = this.r - i;
      L[k] = this.L[i & M] + (this.L[(i + 1) & M] - this.L[i & M]) * f;
      R[k] = this.R[i & M] + (this.R[(i + 1) & M] - this.R[i & M]) * f;
      this.r += this.step;
    }
    return true;
  }
}
registerProcessor("yl-rec", Rec);
registerProcessor("yl-play", Play);
