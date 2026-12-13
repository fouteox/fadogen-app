/**
 * The app's sonic signature, synthesized with the Web Audio API: a short major
 * arpeggio that spins up to the octave and lands on a held C. Authoring the
 * motif in code keeps it free of rights and ships no audio asset.
 *
 * The phrase loops for as long as the crank is held, and stops on release.
 */

/** One note of the jingle; times are seconds relative to the first note. */
export interface JingleNote {
  /** Pitch in hertz. */
  frequency: number;
  /** When the note starts. */
  start: number;
  /** How long the note rings. */
  duration: number;
  /** Peak gain, relative to the master volume. */
  gain: number;
}

// Written like a score, in playing order: the G–C–E–G line climbing to the C
// that lands the motif, over the low C and its fifth.
export const JINGLE_NOTES: readonly JingleNote[] = [
  { frequency: 392.0, start: 0, duration: 0.12, gain: 0.5 }, // G4, the pickup
  { frequency: 130.81, start: 0, duration: 0.95, gain: 0.2 }, // C3, the pad under it
  { frequency: 523.25, start: 0.1, duration: 0.14, gain: 0.7 }, // C5
  { frequency: 659.25, start: 0.22, duration: 0.14, gain: 0.75 }, // E5
  { frequency: 783.99, start: 0.34, duration: 0.16, gain: 0.8 }, // G5
  { frequency: 196.0, start: 0.34, duration: 0.6, gain: 0.13 }, // G3, under the climb
  { frequency: 1046.5, start: 0.5, duration: 0.42, gain: 0.9 }, // C6, the landing
];

/** Seconds of silence between two phrases, so a held crank breathes. */
const LOOP_GAP = 0.25;

const MASTER_VOLUME = 0.22;

/** Fade-in of every note: long enough to avoid a click, short enough to stay percussive. */
const ATTACK = 0.008;

/** Time the oscillators keep running once their envelope has closed. */
const RELEASE = 0.08;

/** Fade applied to the whole jingle when it starts and when it is cut short. */
const FADE = 0.02;

/** An exponential ramp cannot reach zero. */
const SILENCE = 0.0001;

const SPARKLE_GAIN = 0.16;

/** Head start of the first phrase, so the master fade is already open. */
const START_DELAY = 0.02;

/** How far ahead of the audio clock phrases are queued... */
const LOOKAHEAD = 0.6;

/** ...and how often the queue is topped up. */
const SCHEDULER_INTERVAL_MS = 200;

/** How long the whole jingle rings, in seconds. */
export function jingleDuration(): number {
  return JINGLE_NOTES.reduce((end, note) => Math.max(end, note.start + note.duration), 0);
}

/** Seconds per turn of the crank: the phrase plus the breath after it. */
export const JINGLE_LOOP = jingleDuration() + LOOP_GAP;

interface Voice {
  /** Everything ringing, so a stop can silence it in one move. */
  master: GainNode;
  oscillators: OscillatorNode[];
}

let context: AudioContext | null = null;
let voice: Voice | null = null;
let scheduler: ReturnType<typeof setInterval> | null = null;
let nextPhraseAt = 0;

function audioContext(): AudioContext | null {
  if (typeof AudioContext === "undefined") return null;
  context ??= new AudioContext();
  return context;
}

/**
 * Start cranking: play the phrase and keep looping it until `stopJingle`.
 *
 * @returns false when the platform exposes no Web Audio, so the caller can skip
 * its visual feedback instead of animating a silent hold.
 */
export function startJingle(): boolean {
  const audio = audioContext();
  if (!audio) return false;
  if (voice) return true;
  // A WKWebView keeps the context suspended until the page sees a user gesture.
  if (audio.state === "suspended") void audio.resume();

  const master = audio.createGain();
  master.gain.setValueAtTime(SILENCE, audio.currentTime);
  master.gain.linearRampToValueAtTime(MASTER_VOLUME, audio.currentTime + FADE);
  master.connect(audio.destination);

  voice = { master, oscillators: [] };
  nextPhraseAt = audio.currentTime + START_DELAY;
  queuePhrases(audio);
  scheduler = setInterval(() => queuePhrases(audio), SCHEDULER_INTERVAL_MS);
  return true;
}

/**
 * Queue every phrase that starts within the lookahead window. The audio clock
 * stays the authority: the interval only decides when to hand it more work.
 */
function queuePhrases(audio: AudioContext): void {
  const current = voice;
  if (!current) return;
  const horizon = audio.currentTime + LOOKAHEAD;
  while (nextPhraseAt < horizon) {
    for (const note of JINGLE_NOTES) {
      current.oscillators.push(...scheduleNote(audio, current.master, note, nextPhraseAt));
    }
    nextPhraseAt += JINGLE_LOOP;
  }
}

/** Stop the crank: close the master and silence everything still queued. */
export function stopJingle(): void {
  if (scheduler !== null) {
    clearInterval(scheduler);
    scheduler = null;
  }
  const audio = context;
  const current = voice;
  voice = null;
  if (!audio || !current) return;

  const now = audio.currentTime;
  current.master.gain.cancelScheduledValues(now);
  current.master.gain.setValueAtTime(current.master.gain.value, now);
  current.master.gain.linearRampToValueAtTime(0, now + FADE);
  // Notes queued past the fade are reachable through the muted master, but
  // stopping them too keeps the context from carrying them around.
  for (const oscillator of current.oscillators) {
    oscillator.stop(now + FADE);
  }
}

function scheduleNote(
  audio: AudioContext,
  destination: AudioNode,
  note: JingleNote,
  origin: number,
): OscillatorNode[] {
  const at = origin + note.start;

  const envelope = audio.createGain();
  envelope.gain.setValueAtTime(SILENCE, at);
  envelope.gain.linearRampToValueAtTime(note.gain, at + ATTACK);
  envelope.gain.exponentialRampToValueAtTime(SILENCE, at + note.duration);
  envelope.connect(destination);

  // A triangle carries the pitch; a quiet sine an octave up adds the sparkle.
  const partials: { type: OscillatorType; frequency: number; gain: number }[] = [
    { type: "triangle", frequency: note.frequency, gain: 1 },
    { type: "sine", frequency: note.frequency * 2, gain: SPARKLE_GAIN },
  ];

  return partials.map((partial) => {
    const gain = audio.createGain();
    gain.gain.setValueAtTime(partial.gain, at);
    gain.connect(envelope);

    const oscillator = audio.createOscillator();
    oscillator.type = partial.type;
    oscillator.frequency.setValueAtTime(partial.frequency, at);
    oscillator.connect(gain);
    oscillator.start(at);
    oscillator.stop(at + note.duration + RELEASE);

    return oscillator;
  });
}
