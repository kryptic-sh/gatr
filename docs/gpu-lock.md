# GPU lock

Two jobs on one graphics card can run it out of memory or spoil each other's
results. `gatr job --gpu` keeps them apart, whatever their sizes.

```sh
gatr job --size medium --gpu --what "model tests" -- ./gpu-tests.sh
gatr job --size small --gpu=card0 --what "render" -- ./render.sh
```

- **`--gpu`** takes every card: no other GPU job runs beside it. Use it when in
  doubt, and for a job that uses several cards.
- **`--gpu=NAME`** takes one card. It runs beside jobs with other names, but not
  beside one with the same name or one that takes every card.

The name needs the `=`: `gatr job --gpu cargo test` runs `cargo test` with every
card.

## Names

The sessions of a machine have to agree on the names. `gatr` cannot check which
card a command uses, nor that two names mean the same one: `vulkan0` and `card1`
do not keep each other out. If in doubt, leave the name out.

A name is 1 to 64 ASCII letters, digits, `.`, `_`, `-` or `:`. Upper and lower
case are the same. Anything else is refused, a space before or after the name
too.

## Waiting for a card

- **Size and card together:** a GPU job also has a size. It gets its place among
  the jobs of that size and its card at the same moment, or neither. While it
  waits for the card, later jobs of its size go past it.
- **The order** for a card is the same as
  [for a place](sizes-and-priority.md#whose-turn-it-is), but across all sizes. A
  session with small and large jobs for one card gets a turn for each size. A
  job that waits for every card is not passed by later ones that want just one.
- **A card can stand idle:** a GPU job that is the next of its size but waits
  for a place holds its card back from later jobs. Otherwise others could take
  the place and the card in turns, and it would never get both. One further back
  in its size holds no card back.
- **The card is free** when the job
  [has ended](locking.md#how-long-a-job-counts), however it ended. A running job
  whose record cannot be read counts as holding every card.

`gatr status` says whether a small GPU job for every card would start now. While
GPU jobs run or wait, it also has a line for each card with who holds it, for
how long, and who waits for it ([its output](commands.md#gatr-status)).

## Inside a job or a measurement

- **Inside a job** that holds the card, or every card, `--gpu` just runs. Inside
  any other job, or one whose record cannot be read, it is refused with 2: put
  the flag on the outer job. It cannot wait there, as the outer job may be
  waiting for it.
- **Inside a measurement** it always runs. The measurement runs alone and needs
  no flag itself.

## What it does not cover

- Only what is started through `gatr job --gpu` counts. The desktop, a game, or
  a command without the flag still uses the card.
- GPU jobs do not wait for a measurement that
  [has taken too long](locking.md#a-measurement-that-takes-too-long), so one can
  then use a card beside a `--gpu` command inside that measurement.
- In [low compute mode](low-compute-mode.md), GPU jobs are refused.
