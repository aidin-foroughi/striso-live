# striso_audio: the native audio library of Striso Live: the passthrough (sa_core.c), the WAV writer,
# the sa_* API and the self-test, on native-io (third_party/native-io, Sorbet AI's native audio and
# MIDI library, a submodule pinned by commit), whose MIDI API (nio_midi_*) it exports too; and
# striso_audio_check (self-test and hardware checks).
#
# Used two ways:
#   - from windows/CMakeLists.txt (add_subdirectory): builds striso_audio.dll next to the app
#   - on its own, for the self-test:
#       cmake -S packages/striso_audio/native -B build/striso_audio
#       cmake --build build/striso_audio --config Release
#       build/striso_audio/Release/striso_audio_check --selftest <scratch dir>
# macOS app builds use build_macos.sh (a universal dylib) instead.
cmake_minimum_required(VERSION 3.16)
project(striso_audio LANGUAGES C CXX)

option(STRISO_AUDIO_CHECK "Build striso_audio_check (self-test and hardware checks)" ON)

set(NIO_DIR "${CMAKE_CURRENT_SOURCE_DIR}/third_party/native-io" CACHE PATH "native-io's source")
set(NIO_SHARED OFF CACHE BOOL "" FORCE)
set(NIO_CHECK OFF CACHE BOOL "" FORCE)
add_subdirectory("${NIO_DIR}" native-io EXCLUDE_FROM_ALL)

add_library(striso_audio SHARED
  src/striso_audio.c
  src/sa_core.c
  src/sa_platform.c
  src/selftest.c
)
set_target_properties(striso_audio PROPERTIES C_STANDARD 11 C_STANDARD_REQUIRED ON C_VISIBILITY_PRESET hidden)
target_include_directories(striso_audio PRIVATE include)
target_include_directories(striso_audio INTERFACE include)
target_compile_definitions(striso_audio PRIVATE SA_BUILD_DLL)
target_link_libraries(striso_audio PRIVATE nio_objects)
if(MSVC)
  target_compile_definitions(striso_audio PRIVATE _CRT_SECURE_NO_WARNINGS)
  target_compile_options(striso_audio PRIVATE /W3 /utf-8 $<$<NOT:$<CONFIG:Debug>>:/O2>)
  target_link_libraries(striso_audio PRIVATE shell32 ole32)
endif()
# MIDI 2.0 on Windows: the Windows MIDI Services SDK's DLL and .pri go next to the binaries
set(STRISO_MIDI2_DLL "${NIO_MIDI2_FILES}" CACHE INTERNAL "the Windows MIDI Services SDK's files that go next to the exe")
if(STRISO_MIDI2_DLL)
  add_custom_command(TARGET striso_audio POST_BUILD COMMAND ${CMAKE_COMMAND} -E copy_if_different ${STRISO_MIDI2_DLL} "$<TARGET_FILE_DIR:striso_audio>")
endif()

if(STRISO_AUDIO_CHECK)
  add_executable(striso_audio_check tools/striso_audio_check.c)
  set_target_properties(striso_audio_check PROPERTIES C_STANDARD 11)
  target_link_libraries(striso_audio_check PRIVATE striso_audio)
  target_include_directories(striso_audio_check PRIVATE "${NIO_DIR}/include")
  if(MSVC)
    target_compile_definitions(striso_audio_check PRIVATE _CRT_SECURE_NO_WARNINGS)
  elseif(NOT APPLE)
    target_link_libraries(striso_audio_check PRIVATE m)
  endif()
endif()
