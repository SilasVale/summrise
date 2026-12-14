/**
 * What the device still has of a session's output.
 *
 * The device keeps the newest 1 MiB (`terminal::BUFFER_BYTES`) and the cursor is an absolute byte
 * count. A tab whose cursor fell behind the ring is refused, and the refusal names where the retained
 * output starts; the export reads from 0 and, only on that refusal, retries from there — saying in the
 * file how many bytes are gone instead of calling the transcript the whole session.
 */
import {
  terminalEarliestCursorDecision,
  terminalEndCursorDecision,
  terminalTranscriptFileDecision
} from "./logic";

export const RETAINED_BYTES = 1024 * 1024;

/** The start of the retained output when the sentence is the device's too-old refusal, else null. */
export function earliestCursor(sentence: string): number | null {
  return terminalEarliestCursorDecision(sentence);
}

/**
 * The session's end when the sentence is the device's past-the-end refusal, else null.
 *
 * A tab that has to give up catching a moving ring reads the newest output instead of the start of
 * the ring: the start can advance again while that read is in flight, but a cursor just below the
 * end is many bytes inside the retained window and answers with the tail in one round trip.
 */
export function endCursor(sentence: string): number | null {
  return terminalEndCursorDecision(sentence);
}

export type TranscriptRead = (cursor: number) => Promise<{ data: string; cursor: number }>;

export type Transcript = { text: string; from: number; to: number; dropped: number };

/**
 * Read the session's retained output, recovering once from a cursor older than the ring.
 *
 * The first read is at 0. Only a refusal that names the earliest retained byte earns a retry — any
 * other failure is not about the cursor and propagates unchanged.
 */
export async function readTranscript(read: TranscriptRead): Promise<Transcript> {
  try {
    const answer = await read(0);
    return { text: answer.data, from: 0, to: answer.cursor, dropped: 0 };
  } catch (cause) {
    const earliest = earliestCursor(cause instanceof Error ? cause.message : String(cause));
    if (earliest === null) throw cause;
    const answer = await read(earliest);
    return { text: answer.data, from: earliest, to: answer.cursor, dropped: earliest };
  }
}

/** The transcript as one file: what was read, from where, and what the ring no longer has. */
export function transcriptFile(transcript: Transcript, meta: { session: string; at: Date }): string {
  return terminalTranscriptFileDecision(
    transcript.text,
    meta.session,
    meta.at.toISOString(),
    transcript.from,
    transcript.to,
    transcript.dropped,
    RETAINED_BYTES / (1024 * 1024)
  );
}
