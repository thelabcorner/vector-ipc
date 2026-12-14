{
  "targets": [{
    "target_name": "vectoripc",
    "sources": ["native/addon.cc", "../src/core/vipc_status.c", "../src/core/vipc_protocol.c"],
    "include_dirs": ["../include"],
    "defines": ["NAPI_VERSION=8"],
    "cflags_cc": ["-std=c++17"],
    "cflags_cc!": ["-fno-exceptions"],
    "conditions": [
      ["OS=='win'", {
        "sources": ["../src/platform/win/vipc_win_pipe.c"],
        "libraries": ["advapi32.lib"],
        "defines": ["WIN32_LEAN_AND_MEAN", "NOMINMAX", "_WIN32_WINNT=0x0601"],
        "msvs_settings": {"VCCLCompilerTool": {"ExceptionHandling": 1}}
      }, {"sources": ["../src/platform/posix/vipc_posix_unimplemented.c"]}],
      ["OS=='mac'", {"xcode_settings": {"GCC_ENABLE_CPP_EXCEPTIONS": "YES", "CLANG_CXX_LANGUAGE_STANDARD": "c++17"}}],
      ["OS=='linux'", {"cflags": ["-pthread"], "ldflags": ["-pthread"]}]
    ]
  }]
}
