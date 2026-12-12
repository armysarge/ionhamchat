# Turn-based games (MCG1)

Open Games, enter a callsign, choose a game and select Invite. Both stations
need Games. The recipient opens Games to accept or decline. The inviter
starts as X, White or the first player to fire. Each match has two players.
Play multiple matches with the same or different stations. Select any match
to resume. Choose 2D for a flat board. WebGL is optional.

## Transport and recovery

MCG1 uses visible ASCII text in peer chat. Moves queue locally and use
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
| A, D | Accept or decline, invitee only |
| R | Resign during your turn |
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

## Development

From apps/desktop, run npm ci, node --test scripts/games.test.mjs,
npm run check:i18n and npm run build. Add invitation codes and deterministic
action handlers in rules.ts. Games.vue handles chat and profile state,
Board.vue maps legal moves to controls and scene.ts renders Three.js.
Test both perspectives and interrupted matches. Use a new version prefix
for incompatible rule changes.
