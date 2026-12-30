# Text browser and downloads

[简体中文](browser.zh-CN.md) | [Back to the README](../README.md)

Skyward's recovery includes a small text reader for web pages. Open
**Advanced → Text browser**, connect to Wi-Fi, enter an HTTP or HTTPS
address and choose **Open**. A host entered without a scheme uses HTTPS.

## Reading pages

HTML and plain-text responses display as text. Use **Links** to open one
of the page's HTTP/HTTPS links, **Previous page** to return, or **Reload**
to request the current address again. Longer text and link lists have
separate previous/next controls. The reader keeps recent navigation in
memory for the current recovery session.

The reader does not run JavaScript, submit forms, keep a browser profile,
or play audio and video. A site that needs scripts, an interactive sign-in
or a media player may show no useful content. It does not reproduce the
page's CSS layout or show its images.

Page responses are limited to 512 KiB. The reader keeps up to 64 Ki
characters of text and 200 distinct HTTP/HTTPS links. Script, style,
noscript and template contents are omitted. Redirects are checked one by
one; file, data and JavaScript addresses, and web addresses carrying
credentials, are refused. HTTPS uses the existing certificate validation.

HTML with excessive markup, node counts or nesting is refused to keep
page parsing bounded in recovery.

## Downloading to internal storage

Open a file link to see its name, content type and size when provided.
Choose **Download this address** to start saving it; merely opening the
link does not save a file. The same control can save the response at the
current page address.

Decrypt the owner's data before downloading. If Skyward opens the decrypt
page, unlock it, return to the browser and choose Download again. Files go
to:

```text
/data/media/0/Download/Skyward
```

This is `Download/Skyward` in the owner's internal storage, also reachable
through `/sdcard/Download/Skyward` while Skyward has the owner's storage
bound to `/sdcard`. Choose **Downloaded files** to open the folder in
Skyward's file manager.

Downloads show progress and can be stopped. Responses without a reported
size are streamed too. Filenames cannot choose another directory; existing
files are kept and a numbered name is chosen instead. Incomplete temporary
files are removed after cancellation or failure. A new attempt starts a
fresh download rather than resuming an earlier one. A file is limited to
64 GiB and must fit the available space.

## Cloud Genshin

The **Cloud Genshin support plan** entry shows the official address and
offers to read it as text. **The game cannot be played in this reader.**
The entry is not a playable launch shortcut.

Playing requires a complete browser engine and working JavaScript,
streaming video, audio and interactive input. Skyward currently draws its
own recovery UI directly through KMS and has no such engine. Integrating
and validating that runtime is a future task.
