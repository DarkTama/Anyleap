/** One preview picture of Camera Studio, as `vcam/preview.rs` sends it: width and height
 * (`u32`, little endian), then NV12. */

/** BT.709, limited range: the virtual camera names no matrix, and Windows then assumes this
 * one. Primaries and transfer are those of the canvas, so that only the matrix is applied. */
export const PREVIEW_COLOR: VideoColorSpaceInit = {
  matrix: "bt709",
  primaries: "bt709",
  transfer: "iec61966-2-1",
  fullRange: false,
};

export function drawPreview(canvas: HTMLCanvasElement, message: ArrayBuffer | number[]) {
  const bytes = new Uint8Array(message);
  const head = new DataView(bytes.buffer, bytes.byteOffset, 8);
  const codedWidth = head.getUint32(0, true);
  const codedHeight = head.getUint32(4, true);
  const frame = new VideoFrame(bytes.subarray(8), {
    format: "NV12",
    codedWidth,
    codedHeight,
    timestamp: 0,
    colorSpace: PREVIEW_COLOR,
  });
  try {
    if (canvas.width !== codedWidth || canvas.height !== codedHeight) {
      canvas.width = codedWidth;
      canvas.height = codedHeight;
    }
    canvas.getContext("2d")?.drawImage(frame, 0, 0);
  } finally {
    frame.close();
  }
}
