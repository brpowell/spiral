import { getAnalyser } from "@/lib/playback";

export { computeAudioEnergy } from "@spiral/viz-runtime";

export function sampleFrequencyData(
  localDataArrayRef: { current: Uint8Array<ArrayBuffer> | null },
  remoteBins: number[] | null,
): Uint8Array<ArrayBuffer> | number[] | null {
  if (remoteBins) return remoteBins;

  const analyser = getAnalyser();
  if (!analyser) return null;

  if (!localDataArrayRef.current) {
    localDataArrayRef.current = new Uint8Array(analyser.frequencyBinCount);
  }
  const localData = localDataArrayRef.current;
  analyser.getByteFrequencyData(localData);
  return localData;
}

export function sampleTimeDomainData(localDataArrayRef: {
  current: Uint8Array<ArrayBuffer> | null;
}): Uint8Array<ArrayBuffer> | null {
  const analyser = getAnalyser();
  if (!analyser) return null;

  if (
    !localDataArrayRef.current ||
    localDataArrayRef.current.length !== analyser.fftSize
  ) {
    localDataArrayRef.current = new Uint8Array(analyser.fftSize);
  }
  const localData = localDataArrayRef.current;
  analyser.getByteTimeDomainData(localData);
  return localData;
}
