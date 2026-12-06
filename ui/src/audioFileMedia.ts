/** Bounds shared by the Audio File editor and the App draft assignment. */
export const MAX_MEDIA_ID_LENGTH = 128;
export const MAX_AUDIO_FILE_NAME_LENGTH = 255;

/**
 * Both fields are one value: a file may only replace the previous binding when
 * its media ID and display name both fit, so an Undo can never restore one
 * without the other.
 */
export function audioFileMediaProblem(mediaId: unknown, fileName: unknown): "mediaId" | "fileName" | null {
  if (typeof mediaId !== "string" || mediaId.length > MAX_MEDIA_ID_LENGTH) return "mediaId";
  if (typeof fileName !== "string" || fileName.length > MAX_AUDIO_FILE_NAME_LENGTH) return "fileName";
  return null;
}
