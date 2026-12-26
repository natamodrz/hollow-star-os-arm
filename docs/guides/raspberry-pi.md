# Raspberry Pi 3 and Zero 2 W

The same system as on PCs, built for ARM64. It starts from a memory card of 1 GB or more. It works in QEMU, but **no board has started it yet**, so expect problems, and use a card without files that you need.

## Make the card
```bash
tools/raspi-firmware.sh             # once: the firmware of the board, about 3 MB from GitHub
ARCH=aarch64 ./delta.sh card        # target/hollow-star-os-raspi.img and .img.gz
python3 tools/flash_usb.py --card   # asks which card to erase
```
Raspberry Pi Imager can write the `.img.gz` too (*Use custom*, without its own settings).

`tools/raspi-firmware.sh` downloads one fixed version and checks it. The files belong to Broadcom and Raspberry Pi and are not in this repository. They may be passed on for use on a Raspberry Pi, but only together with `LICENCE.broadcom`, which the script puts next to them and `card` on the image. `RASPI_FIRMWARE=<folder>` uses files that are already there.

## What is on it
| Partition | Contents |
| :--- | :--- |
| FAT32, 64 MiB (`/boot`) | Firmware, `config.txt`, the kernel `kernel8.img`, `hollow-star/version` |
| DeltaFS, 256 MiB (`/system`) | Programs of the system |
| DeltaFS, the rest (`/user`) | Your files. The image does not have it: the first start makes it, because only then the size of the card is known |

## Start
- **Screen:** connect HDMI before the power. **Keyboard and mouse:** USB. The Zero 2 W needs an adapter for its USB port, and a hub for both.
- **Network:** the socket of the Raspberry Pi 3B, or a USB adapter with the CDC-ECM standard. There is no Wi-Fi yet, and the socket of the 3B+ does not work.
- **Serial console** `star>`: 115200 baud, pin 8 (TX), pin 10 (RX) and pin 6 (ground), 3.3 V. It shows the messages of the start, which help most when something is wrong.

If nothing is on the screen, look at the green light: a pattern that repeats comes from the firmware, which then misses a file on the card.

## Updates
As on PCs: **Start → Utilities → Update**, from the network or from a USB stick with the folder `hollow-star`. The releases are those of `hollow-star-os-arm`. `ARCH=aarch64 ./delta.sh update-folder` makes the files (`target/update`), and `/user/config/update-url` can have the address of a server of your own.

There is no boot menu. The kernel before the last update stays as `kernel8.old.img`: open the card on another computer and choose it in `config.txt`. If the power failed while Update changed the kernel, `kernel8.img` can be missing. Then rename `kernel8.old.img` to it.

## For AI agents
- [ ] QEMU does not run the firmware and takes the kernel with `-kernel`, so only a board shows whether `config.txt` is right.
- [ ] Never download the firmware or write a card without the user's yes, and never publish an image without `LICENCE.broadcom`.
- [ ] `.dtb` files and overlays come from Linux (GPL-2.0-only). The kernel does not need them; leave them out.
- [ ] `ARCH=aarch64 ./delta.sh ci` starts the image of the card in QEMU, on a copy with 1 GiB.
