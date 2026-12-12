cmake_minimum_required(VERSION 3.13)
project(mali_cycles CXX)
set(CMAKE_CXX_STANDARD 17)
include(FetchContent)
# Arm's counter library at a fixed commit (MIT).
FetchContent_Declare(hwcpipe
    GIT_REPOSITORY https://github.com/ARM-software/HWCPipe.git
    GIT_TAG 378c7b59e2dae87cbbffb0ac9cf96ed13c939823)
FetchContent_MakeAvailable(hwcpipe)
add_executable(mali_cycles mali_cycles.cpp)
target_link_libraries(mali_cycles PRIVATE hwcpipe)
