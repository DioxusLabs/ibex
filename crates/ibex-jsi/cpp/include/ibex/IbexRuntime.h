#pragma once

#ifdef __cplusplus

#include <jsi/jsi.h>
#include <cstddef>
#include <memory>

namespace facebook::ibex {

struct IbexRuntimeConfig {
  /// Maximum heap size in bytes. Pass 0 to use Ibex's default heap limit.
  size_t maxHeapBytes = 0;

  /// When true, immediately binds the lock-free handle pool to the creating thread.
  /// Leave false (the default) when constructing the runtime on a factory thread and executing
  /// JS on a different thread (call `bindIbexRuntimeToCurrentThread` once on the JS thread) or
  /// when running JS on a serial queue whose underlying OS thread may vary between blocks.
  bool bindToCreatingThread = false;

  /// Writes the locale of the user to `out`, without a NUL, and returns its length, or 0 if there is
  /// none. The locale is a BCP 47 tag or an `NSLocale` identifier. It is ignored if it is longer than
  /// `capacity`. `Intl` calls the function each time a script needs the default locale, on the thread
  /// that runs the script. The function must not throw, and must not use the runtime. Without it the
  /// default locale is `en-US`. The React Native factories for Apple platforms and Android set it.
  size_t (*locale)(char* out, size_t capacity) = nullptr;
};

/// Create a new React Native JSI Runtime backed by the Ibex JS/TS VM.
std::unique_ptr<facebook::jsi::Runtime> makeIbexRuntime(
    const IbexRuntimeConfig& config = {});

/// Permanently bind an unbound `IbexRuntime`'s lock-free handle pool to the calling JS thread.
/// Must be called at most once, on the dedicated JS thread. Serialized JS calls on another thread
/// while the bound JS thread is blocked (such as React Native's synchronous main-thread
/// `RuntimeScheduler::executeNowOnTheSameThread`) remain safe: they allocate shared nodes and
/// leave queued owner-node drops for the bound JS thread to drain when it resumes. Runtime
/// teardown must run on the bound JS thread (or after handle drops on that thread have stopped).
/// Safe no-op if already bound or not an `IbexRuntime`.
void bindIbexRuntimeToCurrentThread(facebook::jsi::Runtime& runtime) noexcept;

} // namespace facebook::ibex

#endif // __cplusplus
