// The MCG1 frame: a game move carried as one chat line (games/README.md). Kept apart
// from rules.ts so chat and notifications can tell a move from a message without
// loading the games themselves.

/** `MCG1 <16 hex match id> <sequence> <action>`. */
export const FRAME = /^MCG1 ([0-9a-f]{16}) (0|[1-9]\d{0,4}) ([a-zA-Z0-9]{1,5})$/;

/** Whether a chat line is a game move rather than a message. */
export function isGameMove(body: string): boolean {
  return FRAME.test(body);
}
