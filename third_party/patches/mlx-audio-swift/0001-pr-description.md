<!-- 给上游 Neywa-Labs/mlx-audio-swift 的 PR 说明草稿，对应 0001-qwen3tts-prime-streaming-state-in-small-steps.patch -->

# Qwen3TTS: prime the streaming decoder in small steps to cut voice-clone peak memory

## Summary

In voice-clone (ICL) mode, `generateStream` primes the speech tokenizer decoder with the last 25 reference codec tokens before decoding the generated ones. `primeStreamingState` feeds all 25 tokens to the decoder in a single `streamingStep`. Decoder activations grow with the number of tokens per step, so this one priming step becomes the peak of the whole generation.

This PR feeds the same tokens in steps of at most 10. The streaming decoder is causal and carries its state from step to step, so the output does not change (up to float rounding). Peak memory drops back to the level of the regular streaming steps.

The change is 6 lines in `Qwen3TTSSpeechTokenizerDecoder.primeStreamingState`. The `contextSize` default and the public API are unchanged.

## Measurements

Setup:
- Hardware and software: M5 Max, macOS 27.2, v0.2.2 (`ea001a10`).
- Model: `mlx-community/Qwen3-TTS-12Hz-{0.6B,1.7B}-Base-8bit`.
- Reference clip: 4.3 s.
- Settings: `Memory.cacheLimit` = 512 MB, `generateStream(..., streamingInterval: 0.8)`.

How to read the numbers:
- "MLX active peak" is `Memory.peakMemory`, reset before each phase.
- "Process peak" is `task_vm_info.ledger_phys_footprint_peak` over a run of 10 sentences. One of them is 240 Chinese characters long, which is about 48 s of audio.

| | before | after |
|---|---|---|
| 0.6B Base, MLX active peak during generation | 4.0 GB | 3.1 GB |
| 0.6B Base, process peak (10 sentences) | 4.24 GB | 3.55 GB |
| 1.7B Base, process peak (10 sentences) | 5.20 GB | 4.62 GB |
| Max abs sample diff vs. before (10 sentences) | — | ≤ 0.004 |
| Real-time factor (0.6B) | 0.330 | 0.333 |

Further observations:
- The peak does not depend on sentence length. A 3 s output and a 47 s output both peaked at about 4.0 GB active before the change.
- Reference processing (`prepareReferenceConditioning`) peaks at only about 2.5 GB, so the extra memory is not spent there.
- For comparison, CustomVoice with the same 0.8 s interval (10-token steps, no priming) peaks at about 3.0 GB active.
- Running CustomVoice with 25-token steps (`streamingInterval: 2.0`) peaks at about 4.2 GB, the same level as the single 25-token priming step.

This matters on 8 GB machines: with the change, both CustomVoice and voice cloning with the 0.6B models stay under a 4 GB process budget.

## Testing

- The existing test `Qwen3TTSTests/primedStreamingDecodeMatchesDecodingAfterTheReferenceTail` pins the semantics of priming: the primed streaming output must match decoding after the reference tail. It passes unchanged.
- The rest of the `Qwen3TTS` suite passes. Commands are the ones from CONTRIBUTING.md (`-xcconfig Config/MLX.xcconfig`, `TEST_RUNNER_MLX_ENABLE_TF32=0`).
- End-to-end check with real weights:
  - With the same seeds, the output length is identical.
  - The max abs sample difference against the unpatched build is ≤ 0.004 on all 10 sentences.
  - An ASR round trip (Qwen3-ASR-0.6B) gives the same transcripts (10/10 within threshold) for both 0.6B and 1.7B Base.

I did not add a memory regression test, because peak memory is hard to assert reliably on CI runners. I'm happy to add one if you have a preferred pattern.

## Notes

- The step size of 10 tokens matches the decode chunk at `streamingInterval: 0.8` (0.8 s × 12.5 Hz). It is a fixed constant here. It could instead follow the caller's streaming chunk size if you prefer that. This PR keeps the change minimal.
- Non-streaming `generate()` decodes in chunks of up to 300 tokens (`decodeChunk`). Its peak memory is much higher for long outputs: 8–9.6 GB in the setup above. That is a separate issue and is not touched here.
