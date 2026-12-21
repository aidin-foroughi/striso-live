# striso_audio: the native audio library of Striso Live: the passthrough (sa_core.c), the WAV writer,
# the sa_* API, on ioquay (third_party/ioquay, Sorbet AI's native audio and MIDI library, a
# submodule pinned by commit), whose MIDI API (ioq_midi_*) it exports too.
#   striso_audio          the library the app ships
#   striso_audio_testing  the same with what the tests drive and the self-test (SA_TESTING,
#                         include/striso_audio_test.h; on ioquay's test build, ioquay_testing_objects):
#                         the striso-audio crate's tests, striso_audio_check, the install gate
#   striso_audio_check    self-test and hardware checks (on striso_audio_testing)
#
# Used two ways:
#   - by the app's build and tests (ci/, the striso-audio crate's tests)
#   - on its own, for the self-test:
#       cmake -S native/striso_audio -B build/striso_audio
#       cmake --build build/striso_audio --config Release
#       build/striso_audio/Release/striso_audio_check --selftest <scratch dir>
# macOS: build_macos.sh (universal, through this file).
cmake_minimum_required(VERSION 3.16)
project(striso_audio LANGUAGES C CXX)

option(STRISO_AUDIO_CHECK "Build striso_audio_check (self-test and hardware checks)" ON)

set(IOQ_DIR "${CMAKE_CURRENT_SOURCE_DIR}/third_party/ioquay" CACHE PATH "ioquay's source")
if(NOT EXISTS "${IOQ_DIR}/CMakeLists.txt")
  message(FATAL_ERROR "ioquay is not in ${IOQ_DIR}: it is a submodule. Run: git submodule update --init --recursive")
endif()
# (ioquay builds only what is asked of it in another project: its objects, and its test build's)
set(IOQ_OBJECTS ON CACHE BOOL "" FORCE)
set(IOQ_TEST_BUILD ON CACHE BOOL "" FORCE)
add_subdirectory("${IOQ_DIR}" ioquay EXCLUDE_FROM_ALL)

# a striso_audio library on ioquay's objects ioq; testing: the test build
function(sa_library t ioq testing)
  add_library(${t} SHARED src/striso_audio.c src/sa_core.c src/sa_platform.c)
  set_target_properties(${t} PROPERTIES C_STANDARD 11 C_STANDARD_REQUIRED ON C_VISIBILITY_PRESET hidden)
  target_include_directories(${t} PRIVATE include)
  target_include_directories(${t} INTERFACE include)
  target_compile_definitions(${t} PRIVATE SA_BUILD_DLL)
  target_link_libraries(${t} PRIVATE ${ioq})
  if(testing)
    target_sources(${t} PRIVATE src/selftest.c)
    target_compile_definitions(${t} PRIVATE SA_TESTING)
  endif()
  if(MSVC)
    target_compile_definitions(${t} PRIVATE _CRT_SECURE_NO_WARNINGS)
    target_compile_options(${t} PRIVATE /W3 /utf-8 $<$<NOT:$<CONFIG:Debug>>:/O2>)
    target_link_libraries(${t} PRIVATE shell32 ole32)
  elseif(APPLE)
    target_compile_options(${t} PRIVATE -Wall -Wno-deprecated-declarations -Wno-unused-function)
  endif()
  # MIDI 2.0 on Windows: the Windows MIDI Services SDK's DLL and .pri go next to the binaries
  if(IOQ_MIDI2_FILES)
    add_custom_command(TARGET ${t} POST_BUILD COMMAND ${CMAKE_COMMAND} -E copy_if_different ${IOQ_MIDI2_FILES} "$<TARGET_FILE_DIR:${t}>")
  endif()
endfunction()
sa_library(striso_audio ioquay_objects OFF)
sa_library(striso_audio_testing ioquay_testing_objects ON)

if(STRISO_AUDIO_CHECK)
  enable_testing()
  add_executable(striso_audio_reopen_test tests/reopen.c src/sa_core.c src/sa_platform.c)
  set_target_properties(striso_audio_reopen_test PROPERTIES C_STANDARD 11 C_STANDARD_REQUIRED ON)
  target_include_directories(striso_audio_reopen_test PRIVATE include src)
  target_compile_definitions(striso_audio_reopen_test PRIVATE SA_BUILD_DLL)
  target_link_libraries(striso_audio_reopen_test PRIVATE ioquay_objects)
  if(MSVC)
    target_compile_definitions(striso_audio_reopen_test PRIVATE _CRT_SECURE_NO_WARNINGS)
    target_compile_options(striso_audio_reopen_test PRIVATE /utf-8)
  endif()
  add_test(NAME striso_audio_reopen COMMAND striso_audio_reopen_test)

  add_executable(striso_audio_check tools/striso_audio_check.c)
  set_target_properties(striso_audio_check PROPERTIES C_STANDARD 11)
  target_link_libraries(striso_audio_check PRIVATE striso_audio_testing)
  target_include_directories(striso_audio_check PRIVATE "${IOQ_DIR}/include")
  if(MSVC)
    target_compile_definitions(striso_audio_check PRIVATE _CRT_SECURE_NO_WARNINGS)
  elseif(NOT APPLE)
    target_link_libraries(striso_audio_check PRIVATE m)
  endif()
endif()
