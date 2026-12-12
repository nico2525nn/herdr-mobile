cmake_minimum_required(VERSION 3.22.1)
project(herdr_zstd C)

# Decoder half of the vendored zstd 1.5.7 (BSD; vendor/zstd/LICENSE), from the
# zstd-sys crate the daemon's encoder is built from.
set(ZSTD ${CMAKE_CURRENT_SOURCE_DIR}/vendor/zstd/lib)
add_library(herdr_zstd SHARED
    src/main/cpp/zstd_jni.c
    ${ZSTD}/common/debug.c
    ${ZSTD}/common/entropy_common.c
    ${ZSTD}/common/error_private.c
    ${ZSTD}/common/fse_decompress.c
    ${ZSTD}/common/xxhash.c
    ${ZSTD}/common/zstd_common.c
    ${ZSTD}/decompress/huf_decompress.c
    ${ZSTD}/decompress/zstd_ddict.c
    ${ZSTD}/decompress/zstd_decompress.c
    ${ZSTD}/decompress/zstd_decompress_block.c)
target_include_directories(herdr_zstd PRIVATE ${ZSTD} ${ZSTD}/common)
target_compile_definitions(herdr_zstd PRIVATE
    ZSTD_DISABLE_ASM=1 ZSTD_LEGACY_SUPPORT=0 ZSTD_MULTITHREAD_SUPPORT_DEFAULT=0 ZSTD_TRACE=0)
target_compile_options(herdr_zstd PRIVATE -O3 -fvisibility=hidden)
target_link_options(herdr_zstd PRIVATE -Wl,-z,max-page-size=16384)
