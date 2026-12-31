# Phone uploads

Send photos, videos and other files from your phone straight into a folder on your computer. The phone only needs a web browser, so there's no app to install on it. On the computer, start serv with uploads on and a login:

```sh
serv --write --auth you:pw ~/Pictures
```

Then scan the QR code that serv prints, sign in and tap **Upload**.

<picture>
  <source type="image/webp" srcset="images/phone.webp">
  <img src="images/phone.jpg" alt="Demo: serv --write --auth you:pw ~/Pictures prints a URL and QR code, then a phone opens the folder as a grid, taps Upload and Take photo, the upload queue fills, and image.jpg appears first in the grid">
</picture>

To go the other way, and save a photo or video from serv into the photo gallery of an iPhone or iPad, use [Save to Photos](file-browser.md#save-to-photos). It needs HTTPS.

## Open the folder on your phone

The startup banner ends with a QR code. It holds the first **Network** URL in the banner, including the [random route](configuration.md#random-route) or `--path-prefix` when you use one. Point your phone's camera at it, open the link, and enter the name and password when the browser asks. The QR code doesn't hold them.

- **Same network.** Your phone has to be able to reach the computer, which usually means both are on the same Wi-Fi.
- **More than one network.** With a VPN or Docker on the computer, the first **Network** URL may be one your phone can't reach. Type another **Network** URL from the banner instead.
- **No QR code?** serv leaves it out with `--no-qr` or `-s`, when it listens only on this computer (such as `-a 127.0.0.1`), and when its output doesn't go to a terminal, as under systemd.

## Upload from your phone

Open the folder you want the files in and tap **Upload**. On a phone it's the round button in the bottom corner, and on a wider screen such as a tablet it's in the header. It opens a menu:

| Choice | What it does |
| --- | --- |
| **Choose files** | Opens your phone's file picker. You can pick several files at once |
| **Take photo** | Opens the camera for a photo |
| **Record video** | Opens the camera for a video |
| **New paste** | [Saves text](write-mode.md#new-paste) you type or paste as a file |
| **New file** | Makes a text file with a name you choose. Shown only where [editing](write-mode.md#editing-in-the-browser) is allowed, as with `--write` |

A panel at the bottom shows progress, speed and time left, and you can cancel uploads there. A large upload [carries on where it stopped](write-mode.md#resumable-uploads) after a dropped connection. If you set `--max-upload`, it caps the size of each file, so leave room for long videos.

On a phone the panel covers the round **Upload** button. To add more, wait for the uploads to finish and close the panel with its **×** button.

## Take photo and Record video

Each opens your phone's camera, asking for the rear one, and uploads the shot into the folder you're in. You get one shot at a time. For the next one, close the uploads panel and tap **Upload** again.

These two choices are for touch devices. In a desktop browser, **Upload** opens the file picker straight away.

## When a name is taken

What happens depends on how you added the file:

- **Take photo** and **Record video** never ask and never replace. serv keeps both and numbers the new one. An iPhone names every photo `image.jpg`, so the next one is saved as `image (1).jpg`.
- **Choose files** asks what to do: **Skip** the file or **Keep both**. Where deleting is allowed too (`--write` or `--allow-delete`), it also offers **Overwrite**. With several clashes, tick **Do the same for every conflict in this upload** to answer once.

## What it needs

Uploading from a phone needs only `--allow-upload`. Use it instead of `--write` to collect files without letting anyone rename, delete or replace what's there:

```sh
serv --allow-upload --auth you:pw ~/inbox
```

serv listens on your network by default, and there it won't start with `--write` or any `--allow-*` switch without a login: `--auth`, or `--username` and `--password`. See the write-mode [safety checks](write-mode.md#safety-checks).

Over plain HTTP, the password and your files cross the network unencrypted. On a network you don't trust, use `--tls` or put serv [behind a reverse proxy](reverse-proxy.md). For more on logins, see [Logins and permissions](auth.md). For the banner, ports and addresses, see [Configuration](configuration.md#ports-and-addresses).
