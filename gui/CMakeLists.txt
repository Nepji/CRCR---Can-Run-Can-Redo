cmake_minimum_required(VERSION 3.22)
file(READ "${CMAKE_CURRENT_SOURCE_DIR}/../VERSION" CRCR_VERSION)
string(STRIP "${CRCR_VERSION}" CRCR_VERSION)
project(crcr-gui VERSION "${CRCR_VERSION}" LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
find_package(Qt6 6.5 REQUIRED COMPONENTS Core Gui Qml Quick QuickControls2 QuickTest)
qt_standard_project_setup(REQUIRES 6.5 SUPPORTS_UP_TO 6.11)

qt_add_executable(crcr-gui src/main.cpp src/crcr.cpp src/crcr.h)
qt_add_qml_module(crcr-gui
  URI Crcr
  VERSION 1.0
  RESOURCE_PREFIX /qt/qml
  QML_FILES qml/Main.qml qml/LaunchSheet.qml qml/LimitList.qml)
qt_add_resources(crcr-gui texts
  PREFIX /texts
  BASE "${CMAKE_CURRENT_SOURCE_DIR}/../texts"
  FILES "${CMAKE_CURRENT_SOURCE_DIR}/../texts/en.json" "${CMAKE_CURRENT_SOURCE_DIR}/../texts/uk.json")
target_include_directories(crcr-gui PRIVATE src)
target_link_libraries(crcr-gui PRIVATE Qt6::Core Qt6::Gui Qt6::Qml Qt6::Quick Qt6::QuickControls2)

enable_testing()
qt_add_executable(gui-tests tests/main.cpp)
target_link_libraries(gui-tests PRIVATE Qt6::QuickTest)
add_test(NAME gui-tests
  COMMAND gui-tests -input "${CMAKE_CURRENT_SOURCE_DIR}/tests")
set_tests_properties(gui-tests PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen;QT_QUICK_BACKEND=software")
