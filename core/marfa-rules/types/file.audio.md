**Use for**

- A recording, a music file or a voice memo.

**Transcript**

- What is said is its own item, not a field here: a `core.file` holding WebVTT, with `mime_type` `text/vtt`, so each line keeps its time and a player can jump to it.
- `derived-from` runs from the transcript to this recording. When saving the transcript, `derived-from` names the recording.
- The transcript stays when the recording is deleted.
