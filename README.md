# Ravana

*Ten heads. Thirty-two threads. One throne.*

> Hear me, traveller. I am Ravana, lord of golden Lanka, master of the arts
> the gods kept for themselves. When lesser kings needed a bridge of stones to
> cross the sea, I flew over it in the Pushpaka.
>
> You carry a scroll written for a distant green kingdom, a land where mind
> and hand share one memory. Your own land is divided: its mind and its hands
> keep separate memories, and its forge speaks another tongue. Such a scroll
> dies at the shore.
>
> I do not row. I set each of my ten heads to its own labour, I teach your
> forge the old tongue, and I carry the scroll across whole, so that it lives
> on your soil as it lived at home, swift and unbroken.

## The laws of my court

- **Bring your own scroll.** I keep nothing of the green kingdom in my halls,
  and I never will.
- **The shrine is sacred.** I read from the place where your scroll rests and
  I write nothing there, ever. All that I make, I keep in my own palace,
  `%LOCALAPPDATA%\Ravana`.
- **Command me as you please.** Keys and mouse are as welcome in my court as
  the old instruments of the green kingdom.

## Summoning me

Forge me with the tools of the Rust smiths:

```powershell
cargo build --release -p ravana
```

Then bid me judge your realm. Point me at the shrine and I will say, touching
nothing, whether your forge, your memory and your scroll are worthy:

```powershell
.\target\release\ravana.exe --game-dir 'E:\Path\To\Your\Scroll' doctor
```

`ravana paths` tells you where I read and where I keep my treasures.

## Serving in my court

```powershell
cargo xtask install-hooks   # gatekeepers stand at every commit
cargo xtask ci              # every trial in turn; fail one and you leave
```

## The covenant

My court stands open under the GPL-3.0-or-later. See [LICENSE](LICENSE).
