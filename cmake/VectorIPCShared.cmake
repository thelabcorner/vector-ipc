# Keep a single native source list; never reimplement the wire protocol in SDKs.
get_target_property(_vipc_sources vectoripc SOURCES)
add_library(vectoripc_abi1 SHARED ${_vipc_sources})
add_library(VectorIPC::vectoripc_abi1 ALIAS vectoripc_abi1)
target_include_directories(vectoripc_abi1 PUBLIC
    $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>
    $<INSTALL_INTERFACE:${CMAKE_INSTALL_INCLUDEDIR}>
    PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/src)
if(WIN32)
    target_sources(vectoripc_abi1 PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/cmake/vectoripc_abi1.def)
    target_link_libraries(vectoripc_abi1 PRIVATE advapi32)
    target_compile_definitions(vectoripc_abi1 PRIVATE WIN32_LEAN_AND_MEAN NOMINMAX _WIN32_WINNT=0x0601)
    set_target_properties(vectoripc_abi1 PROPERTIES PREFIX "")
endif()
if(MSVC)
    target_compile_options(vectoripc_abi1 PRIVATE /W4 /WX /sdl /guard:cf)
    target_link_options(vectoripc_abi1 PRIVATE /guard:cf)
else()
    target_compile_options(vectoripc_abi1 PRIVATE -Wall -Wextra -Wpedantic -Wshadow -Wconversion)
endif()
set_target_properties(vectoripc_abi1 PROPERTIES VERSION ${PROJECT_VERSION} SOVERSION 1)
install(TARGETS vectoripc_abi1 EXPORT VectorIPCTargets
    ARCHIVE DESTINATION ${CMAKE_INSTALL_LIBDIR}
    LIBRARY DESTINATION ${CMAKE_INSTALL_LIBDIR}
    RUNTIME DESTINATION ${CMAKE_INSTALL_BINDIR})