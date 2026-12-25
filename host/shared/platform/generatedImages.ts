type GeneratedImageAsset = { path: string; mimeType: string; size: number };

/** Saving is easy; showing it is not: clients cannot read an image block's
 * file from the host yet, so say so instead of storing files nobody can see. */
export async function saveGeneratedImage(_input: {
  data: string;
  name: string;
}): Promise<GeneratedImageAsset> {
  throw new Error("generated images are not supported on a remote host yet");
}

export async function deleteGeneratedImages(_paths: string[]): Promise<void> {}
