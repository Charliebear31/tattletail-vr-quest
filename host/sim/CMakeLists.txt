# VR simulator (PC): the Quest host's game loop with a scripted headset. Built by tools/build-sim.ps1.
cmake_minimum_required(VERSION 3.20)
project(tatsim C)

set(HOST ${CMAKE_CURRENT_LIST_DIR}/..)
set(GEN ${HOST}/../gen)
file(GLOB GEN_SOURCES ${GEN}/tat_*.c)
set_source_files_properties(${GEN_SOURCES} PROPERTIES COMPILE_OPTIONS "-O2;-w")

add_executable(tatsim
    ${GEN_SOURCES}
    ${HOST}/wasm-rt/wasm-rt-impl.c
    ${HOST}/wasm-rt/wasm-rt-mem-impl.c
    ${HOST}/wasm-rt/wasm-rt-exceptions-impl.c
    ${HOST}/jg_core.c
    ${HOST}/vr/gfx_vr.c
    ${HOST}/vr/vr_app.c
    main_sim.c)
target_include_directories(tatsim PRIVATE ${HOST} ${HOST}/wasm-rt ${GEN} ${SDL2_DIR}/include ${SDL2_DIR}/include/SDL2)
target_compile_definitions(tatsim PRIVATE WASM_RT_USE_MMAP=0 WASM_RT_MEMCHECK_BOUNDS_CHECK=1 SDL_MAIN_HANDLED WASM_RT_MAX_CALL_STACK_DEPTH=20000)
target_link_options(tatsim PRIVATE -Wl,--stack,268435456)
target_compile_options(tatsim PRIVATE -O2)
target_link_libraries(tatsim PRIVATE ${SDL2_DIR}/lib/libSDL2.a opengl32 ole32 uuid
    m dinput8 dxguid user32 gdi32 winmm imm32 oleaut32 shell32 setupapi version)
