# Turn-based games (MCG1)

The Games page offers tic-tac-toe, chess, Battleships and Four in a Row. Island Survival
and Frequency Wars stay in the rules and their tests but are hidden for now (`OFFERED` in
rules.ts): they are not offered, and their matches are not listed.

Choose Games from the left menu, enter a callsign, choose a game and select Invite.
From an open chat or its history, select Start game, pick a game and select
Invite. This uses the displayed callsign even when another station is live.
The chat draft stays in place. Invitations queue until a link is available. Both stations
need Games. The recipient opens Games to accept or decline. The inviter
starts as X, White or the first player to fire. Each match has two players.
Play multiple matches with the same or different stations. Select any match
to resume. Choose 2D for a flat board. WebGL is optional.

## Transport and recovery

MCG1 uses visible ASCII text in peer chat. Chat shows each move as a short
"Game move" note (the raw frame is in its tooltip). A frame from the other station
raises a desktop notice that opens Games (an invitation, your turn, accepted,
declined or gave up; under the Messages switch), counts beside Games and not as
an unread chat message (owner, 16 Dec 2026). Moves queue locally and use
MercuryChat's normal connection and receipts. Connect to each opponent to
deliver queued turns. Retry failed or uncertain sends in Games or Chats.
Invitations and shots require explicit replies. No automatic dialling.

The match key combines the active profile, chat peer and random 64-bit ID.
On opening Games, replay the profile's chat rows in local sequence order and
merge live changes by row ID. Large archives can take time to read. Preserve
chat history and, for Battleships, WebView local storage on the original
station. Never regenerate a lost fleet mid-game.

## Wire format

Each frame has four fields separated by single spaces. The match ID is 16
lowercase hexadecimal digits. Sequence numbers start at zero and increase
by one per valid action. Infer the sender from chat direction and peer.

```text
MCG1 80154b09b176adfe 0 IC
MCG1 80154b09b176adfe 1 A
MCG1 80154b09b176adfe 2 e2e4
```

| Action | Meaning |
| --- | --- |
| IT, IC, IB | Invite to tic-tac-toe, chess or Battleships |
| IF, II | Invite to Four in a Row or Island Survival |
| 1 through 7 | Drop a counter into a column from left to right in Four in a Row |
| M00 through M24 | Move on the island in row order from A1 to E5 |
| B | Build the island rescue beacon at C3 |
| A, D | Accept or decline, invitee only |
| R | Give up, by either station at any time, also on the other's turn; before the invitation is answered it withdraws it. Its number is the next one, or the one just used (a give-up that crossed a move), and the move it crossed is then ignored. Older builds take R only on your own turn |
| 0 through 8 | Tic-tac-toe cells in reading order |
| e2e4, e7e8q | Chess coordinates with optional promotion q, r, b or n |
| F00 through F99 | Fire at A1 through J10 in row order |
| H, M | Defender confirms hit or miss and takes the next turn |

Ignore invalid moves, duplicates, missing predecessors, wrong senders and
actions after termination. There is no remote snapshot repair. A defender
must receive the report's chat receipt before sending the next shot.
Random straight ships of lengths 5, 4, 3, 3 and 2 can touch but never overlap.
17 hits win. Reports are trusted. Manually typed valid frames count as
actions. This casual protocol adds no authentication or anti-cheat layer.

## Four in a Row and Island Survival

Both stations need the updated Games build. In Four in a Row, select a column
to drop a counter into the lowest free space. Four matching counters in any
straight line win. The inviter plays X in the theme's first player colour and the guest plays O
in the second player colour.

Island Survival is cooperative. Start with 10 shared food and 20 actions.
Move horizontally or vertically into an adjacent free land tile. Gather
resources once by stepping onto them. Trees yield one wood, rocks yield
one metal and fruit gives four food. Each action consumes one food.
Gather five wood and three metal, then have either player stand at the
central camp and spend an action to build the beacon. Both players win
together, even if building uses the last food or the last action.

## Frequency Wars

Invite with IW. The inviter plays X from A4 and the guest plays O from G4.
Each starts with a level 2 station and 4 power. Select a tile to inspect
the signals. Outlined squares offer an affordable action. The game uses a
fixed 7 by 7 terrain and a simplified propagation model.

| Action | Effect |
| --- | --- |
| L00 to L48 | Build a level 1 repeater for 2 power |
| S00 to S48 | Build a level 2 station for 4 power |
| U00 to U48 | Upgrade one friendly antenna by one level for 3 power, maximum level 3 |
| P | Recharge 2 power instead of building |

Number squares in row order from A1 to G7. Build on empty squares receiving
your signal, even if the opponent is stronger there. Each site emits its level
plus one, plus the round modifier, plus one on hills. Signal drops by one
per orthogonal step, or two when entering forest. Only the strongest path
per player counts. After both players act, each square awards one point to
the stronger signal. Equal strengths score zero. Both players regain two
power before the next round. Highest cumulative score after ten rounds wins.
The terrain and modifiers live in frequency.ts. Moves require no live data.

## Development

From apps/desktop, run npm ci, node --test scripts/games.test.mjs,
npm run check:i18n and npm run build. Add invitation codes and deterministic
action handlers in rules.ts. Games.vue handles chat and profile state,
Board.vue maps legal moves to controls and scene.ts renders Three.js.
Every board colour is a theme token (`--game-*` and the status colours); scene.ts reads them
through palette.ts and repaints when the theme changes.
Test both perspectives and interrupted matches. Use a new version prefix
for incompatible rule changes.
