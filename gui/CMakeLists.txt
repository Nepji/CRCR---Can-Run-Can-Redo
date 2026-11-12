cmake_minimum_required(VERSION 3.22)
file(READ "${CMAKE_CURRENT_SOURCE_DIR}/../VERSION" CRCR_VERSION)
string(STRIP "${CRCR_VERSION}" CRCR_VERSION)
project(crcr-gui VERSION "${CRCR_VERSION}" LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
find_package(Qt6 6.5 REQUIRED COMPONENTS Core Gui Qml Quick QuickControls2 QuickTest Test)
qt_standard_project_setup(REQUIRES 6.5 SUPPORTS_UP_TO 6.11)

qt_add_executable(crcr-gui src/main.cpp src/crcr.cpp src/crcr.h src/texts.cpp src/texts.h)
qt_add_qml_module(crcr-gui
  URI Crcr
  VERSION 1.0
  RESOURCE_PREFIX /qt/qml
  QML_FILES qml/Main.qml qml/LaunchSheet.qml qml/LimitList.qml)
set(TEXTS "${CMAKE_CURRENT_SOURCE_DIR}/../texts/en.json" "${CMAKE_CURRENT_SOURCE_DIR}/../texts/uk.json")
qt_add_resources(crcr-gui texts
  PREFIX /texts
  BASE "${CMAKE_CURRENT_SOURCE_DIR}/../texts"
  FILES ${TEXTS})
option(CRCR_PORTABLE "crcr-gui loads Qt's plugins and QML only from qt/ beside it" OFF)
if(CRCR_PORTABLE)
  qt_add_resources(crcr-gui conf PREFIX /qt/etc FILES qt.conf)
  target_compile_definitions(crcr-gui PRIVATE CRCR_PORTABLE)
endif()
target_include_directories(crcr-gui PRIVATE src)
target_link_libraries(crcr-gui PRIVATE Qt6::Core Qt6::Gui Qt6::Qml Qt6::Quick Qt6::QuickControls2)

enable_testing()
qt_add_executable(gui-tests tests/main.cpp)
target_link_libraries(gui-tests PRIVATE Qt6::QuickTest)
add_test(NAME gui-tests
  COMMAND gui-tests -input "${CMAKE_CURRENT_SOURCE_DIR}/tests")
set_tests_properties(gui-tests PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen;QT_QUICK_BACKEND=software")

# Stands in for `crcr`; lies beside crcr-tests, where the class looks for it.
add_executable(fake-crcr tests/fake_crcr.cpp)
set_target_properties(fake-crcr PROPERTIES OUTPUT_NAME crcr RUNTIME_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/fake")
qt_add_executable(crcr-tests tests/tst_crcr.cpp tests/crcr_fixture.h src/crcr.cpp src/crcr.h src/texts.cpp src/texts.h)
set_target_properties(crcr-tests PROPERTIES RUNTIME_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/fake")
# Not named `texts`: that would write the same generated file as crcr-gui's.
qt_add_resources(crcr-tests texts_test
  PREFIX /texts
  BASE "${CMAKE_CURRENT_SOURCE_DIR}/../texts"
  FILES ${TEXTS})
target_include_directories(crcr-tests PRIVATE src)
target_compile_definitions(crcr-tests PRIVATE TESTS_DIR="${CMAKE_CURRENT_SOURCE_DIR}/tests")
target_link_libraries(crcr-tests PRIVATE Qt6::Core Qt6::Test)
add_dependencies(crcr-tests fake-crcr)
add_test(NAME crcr-tests COMMAND crcr-tests)
set_tests_properties(crcr-tests PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen;QT_QUICK_BACKEND=software" TIMEOUT 120)

# The window and the program itself; the fake lies beside it too.
qt_add_executable(crcr-window-tests tests/tst_window.cpp tests/crcr_fixture.h src/crcr.cpp src/crcr.h src/texts.cpp src/texts.h)
set_target_properties(crcr-window-tests PROPERTIES RUNTIME_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/fake")
qt_add_resources(crcr-window-tests texts_window
  PREFIX /texts
  BASE "${CMAKE_CURRENT_SOURCE_DIR}/../texts"
  FILES ${TEXTS})
target_include_directories(crcr-window-tests PRIVATE src)
target_compile_definitions(crcr-window-tests PRIVATE TESTS_DIR="${CMAKE_CURRENT_SOURCE_DIR}/tests"
  QML_DIR="${CMAKE_CURRENT_SOURCE_DIR}/qml" PICTURES_DIR="${CMAKE_BINARY_DIR}/pictures" GUI_PROGRAM="$<TARGET_FILE:crcr-gui>")
target_link_libraries(crcr-window-tests PRIVATE Qt6::Core Qt6::Gui Qt6::Qml Qt6::Quick Qt6::Test)
add_dependencies(crcr-window-tests fake-crcr crcr-gui)
add_test(NAME crcr-window-tests COMMAND crcr-window-tests)
# Without the last one Qt may log to the journal, and the check of standard error sees nothing.
set_tests_properties(crcr-window-tests PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen;QT_QUICK_BACKEND=software;QT_FORCE_STDERR_LOGGING=1" TIMEOUT 120)
