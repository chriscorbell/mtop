<p align="center"><img src="assets/icon.svg" width="88" alt=""></p>
<h1 align="center">mtop</h1>
<p align="center">A fast system monitor for Apple Silicon Macs, in the spirit of <a href="https://github.com/aristocratos/btop">btop</a>. Written in Rust.</p>

![mtop showing CPU, GPU, memory, power, network, disks and processes](assets/screen.svg)

<sub>All screenshots show the made-up Mac from `mtop --demo`.</sub>

## What it shows

- **CPU**: every core, grouped into its real clusters, with clock speed, temperature and power.
- **GPU**: usage, clock, temperature, power and memory, plus **GPU use per process**.
- **Neural Engine**: power, and which process is using it.
- **Memory**: app, wired, compressed and cached, the way Activity Monitor counts them, with memory pressure, swap and bandwidth.
- **Power**: what the whole machine draws and where it goes, battery, charger, fans and thermal pressure.
- **Watts per process**: CPU, GPU and Neural Engine power added together.
- **Network and disks**: rates and totals per interface and volume, traffic per process and each process's open connections.
- **Other users' processes without sudo**: CPU, memory and power for `WindowServer`, `kernel_task` and the other daemons.

It's one 0.9 MB binary with no runtime dependencies.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/chriscorbell/mtop/main/install.sh | sh
```

That downloads the [latest release](https://github.com/chriscorbell/mtop/releases/latest), checks its checksum and puts `mtop` in `/usr/local/bin` if you can write there, or `~/.local/bin`. Set `MTOP_INSTALL_DIR` to pick another folder.

Or build it with Rust 1.88 or newer:

```sh
cargo install --locked --git https://github.com/chriscorbell/mtop
```

Don't use `cargo install mtop`. That name on crates.io belongs to an unrelated memcached tool.

## Speed

Measured against btop 1.4.8, built from source with GPU support:

| | mtop | btop |
|---|---|---|
| CPU, updating every second | 1.6–2.1% of one core | 3.0–3.4% |
| CPU, updating every 2 seconds | 1.2–1.4% | 1.6–1.8% |
| CPU, updating every 100 ms | 5–7% | 26–29% |
| Power, updating every second | 4 mW | 12 mW |
| Sent to the terminal | 9 KB/s | 29 KB/s |
| Time to the first full screen | 20–45 ms | 245–250 ms |
| Memory | 10–11 MB | 9–10 MB |

<sub>M5 Pro, macOS 27.2.1, about 985 processes, every panel open in both, a 160×48 terminal. Each run measured 20 seconds after a 5-second warm-up (7 after 3 at 100 ms), and the CPU figure includes helper processes. The ranges cover repeated runs.</sub>

Both programs list themselves with much smaller numbers, because their process lists show a share of the whole machine. For 100% to mean one core instead, as in Activity Monitor and `top`, press `o` and set **Process CPU %** to `core`.

`mtop --bench` prints what each kind of reading costs on your Mac.

## Keys

Press `?` for the full list. The mouse works too: click a column to sort by it, a process to select it, or scroll.

| Key | |
|---|---|
| `↑` `↓` `j` `k` | select a process |
| `enter` | details: graphs, energy, open connections, instructions per cycle |
| `/` | filter |
| `←` `→` | sort by another column. `r` reverses it |
| `c` | sort by CPU. Again switches between `cpu lazy` and `cpu direct` |
| `g` `m` `w` | sort by GPU, memory or watts |
| `t` | tree view. `space` folds a branch |
| `x` `X` | send TERM or KILL, after asking. The list has the other signals too |
| `n` | change the nice value |
| `1` – `7` | show or hide a panel |
| `z` `tab` | zoom the process list, or the next panel |
| `-` `=` | update 100 ms faster or slower, from 100 ms to 2 s, as in btop |
| `p` | pause |
| `T` | next theme |
| `S` | save the screen as an SVG |
| `o` | options |

`cpu lazy` is the default and works as in btop. It sorts by average use since each process started, so the list holds still, and moves up anything that's hogging the CPU now. `cpu direct` sorts by use right now. The arrows in the top right corner of the process list step through every order.

### Filters

Words match the name, arguments, user or PID. Every term has to match, and `!` turns one around.

```
chrome !helper        processes with "chrome" but not "helper"
user:root cpu>5       root's processes showing over 5% CPU
mem>1g                over 1 GB of memory
gpu>0 power>0.5       using the GPU and over half a watt
```

The fields are `name:`, `user:` and `pid:`, and `cpu`, `gpu`, `mem`, `power`, `net`, `disk` and `threads` with `>` or `<`.

![The tree view with one process's details open](assets/details.svg)

## Settings and themes

Everything in the options menu (`o`) is saved in `~/.config/mtop/config.toml`.

`mtop --theme list` lists the built-in themes. The default, `auto`, follows your terminal's light or dark background. btop's `.theme` files work as well: put them in `~/.config/mtop/themes`.

<details><summary>The light theme</summary>

![The same screen in the light theme](assets/light.svg)

</details>

## Scripts

`--json` prints one object per reading, with everything the screen shows. A process's `cpu` is always in percent of one core there.

```sh
mtop --json | jq '.power.system'
mtop --json -n 0 -i 5 | jq -c '[.time, .cpu.usage, .gpu.usage]'     # until you stop it
mtop --svg screen.svg --size 160x48                                 # a picture of the screen
```

## Where the numbers come from

mtop reads the kernel, IOKit, the SMC and IOReport directly. Some of that is private API, so a macOS update could break a reading. When one is missing, mtop leaves it out and shows the rest.

Some figures are estimates, marked with `~`:

- **CPU power on the M5.** The chip's own energy counters read zero, so mtop adds up the energy macOS bills to each process.
- **Memory bandwidth**, which comes from a histogram of bandwidth levels.
- **Some daemons.** Without sudo, macOS only reports CPU, memory and energy for a group of related processes. Most daemons are alone in their group, so their numbers are exact. The rest are split using what `ps` says.

A process's GPU watts are its share of the GPU's time, applied to the GPU's power. With sudo, mtop can also show other users' thread counts and peak memory.

## Tested on

An M5 Pro with macOS 27.2.1 by hand, and GitHub's virtual M1 Macs with macOS 15 and 26 automatically. Virtual machines have no power, clock or temperature sensors, so those readings are unproven on the M1 to M4. The binary is built to run on macOS 12 and newer, but nothing older than 15 has been tried.

If something looks wrong on yours, please [open an issue](https://github.com/chriscorbell/mtop/issues) with the output of `mtop --json`. That output includes your computer's name, process list and connections, so take out what you don't want to share.

## Development

```sh
cargo run --release              # on a Mac
cargo run --release -- --demo    # anywhere, including Linux
cargo test
```

The only dependencies are `libc` and `unicode-width`. To build the Mac binary on Linux, install [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) and run `cargo zigbuild --release --target aarch64-apple-darwin`. `cross/Frameworks` has the linker stubs for it.

## License

[MIT](LICENSE)
