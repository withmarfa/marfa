import type { MarfaClient } from "../client/api.js";
import type {
  ApiResponse,
  BlobUploadResponse,
  TestContext,
} from "../client/types.js";
import { trackItem } from "./setup.js";

export async function uploadReferenced(
  client: MarfaClient,
  ctx: TestContext,
  data: Uint8Array,
  mimeType: string,
): Promise<ApiResponse<BlobUploadResponse>> {
  const upload = await client.uploadBlob(data, mimeType);
  if (!upload.ok) return upload;
  await referenceBlob(client, ctx, upload.data.hash);
  return upload;
}

export async function referenceBlob(
  client: MarfaClient,
  ctx: TestContext,
  hash: string,
): Promise<void> {
  const note = await client.createItem({
    type: "core.note",
    source: ctx.source,
    properties: { body: `![bytes](${hash})` },
  });
  if (!note.ok) {
    throw new Error(
      `could not reference ${hash}: ${JSON.stringify(note.error)}`,
    );
  }
  trackItem(ctx, note.data.item.id);
}
