// The two models the local recognition provider can run. The ids are also the names of the
// directories they are installed in and the value saved in `stt_models['local-sensevoice']`.
export const LOCAL_MODEL_QWEN3 = 'qwen3-asr-0.6b-int8-2026-03-25'
export const LOCAL_MODEL_FIRERED = 'fireredasr2-aed-int8-2026-02-26'

export type LocalModelId = typeof LOCAL_MODEL_QWEN3 | typeof LOCAL_MODEL_FIRERED

/** The model a saved name stands for; a missing or unknown name is Qwen3, as in older installs. */
export function resolveLocalModel(saved: string | undefined): LocalModelId {
  return saved === LOCAL_MODEL_FIRERED ? LOCAL_MODEL_FIRERED : LOCAL_MODEL_QWEN3
}
