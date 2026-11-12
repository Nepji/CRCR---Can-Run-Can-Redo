#include "crcr.h"
#include "texts.h"

#include <QDir>
#include <QDirIterator>
#include <QFile>
#include <QFileInfo>
#include <QGuiApplication>
#include <QLibraryInfo>
#include <QQmlApplicationEngine>
#include <QQuickWindow>
#include <QStringDecoder>

#include <cstdio>
#include <filesystem>

#include <fcntl.h>
#include <unistd.h>

int main(int argc, char *argv[])
{
    QString file, problem = "gui_no_file";
    std::error_code noCwd;
    const std::string cwd = std::filesystem::current_path(noCwd).native();
    if (argc == 2) {
        QByteArray name = argv[1];
        // No cleaning of `..`: with links it would name another file.
        if (!name.startsWith('/') && !noCwd)
            name.prepend('/').prepend(QByteArray::fromStdString(cwd));
        QStringDecoder utf8(QStringDecoder::Utf8, QStringDecoder::Flag::Stateless);
        file = utf8(name);
        problem = utf8.hasError() ? "gui_bad_name" : name.startsWith('/') ? "" : "gui_no_file";
        if (!problem.isEmpty())
            file.clear();
    }

#ifdef CRCR_PORTABLE
    // The carried Qt has no X11 part; without this it would abort.
    const QByteArray platform = qgetenv("QT_QPA_PLATFORM");
    if ((platform.isEmpty() || platform == "wayland") && qEnvironmentVariableIsEmpty("WAYLAND_DISPLAY")
        && qEnvironmentVariableIsEmpty("WAYLAND_SOCKET")) {
        std::fprintf(stderr, "%s\n", qUtf8Printable(texts::text(texts::catalogue(), "gui_no_wayland", {})));
        return 3;
    }
    // Load code only from qt/, never from files planted beside the program (packaging/portable/check.sh, T3).
    const QString dir = QFileInfo(QStringLiteral("/proc/self/exe")).canonicalPath();
    // Qt drops the program's folder only if it was listed before setLibraryPaths; a fd path has no ':' to split.
    const int fd = ::open(QFile::encodeName(dir).constData(), O_PATH | O_DIRECTORY | O_CLOEXEC);
    if (fd < 0) {
        std::perror("crcr-gui");
        return 1;
    }
    const bool hadPath = qEnvironmentVariableIsSet("QT_PLUGIN_PATH");
    const QByteArray oldPath = qgetenv("QT_PLUGIN_PATH");
    qputenv("QT_PLUGIN_PATH", "/proc/self/fd/" + QByteArray::number(fd));
    QCoreApplication::setLibraryPaths({dir + QStringLiteral("/qt/plugins")});
    qunsetenv("QT_PLUGIN_PATH");
#endif
    // Qt must never read a file name as one of its own options.
    int one = 1;
    QGuiApplication app(one, argv);
#ifdef CRCR_PORTABLE
    ::close(fd);
    // `crcr` and the programs it starts get the user's own value.
    if (hadPath)
        qputenv("QT_PLUGIN_PATH", oldPath);
#endif
    // Drawn by the processor: a broken driver cannot stop a still window.
    QQuickWindow::setGraphicsApi(QSGRendererInterface::Software);
    app.setQuitOnLastWindowClosed(false);

    Crcr crcr;
    QQmlApplicationEngine engine;
#ifdef CRCR_PORTABLE
    engine.setImportPathList({QStringLiteral("qrc:/qt/qml"), QStringLiteral("qrc:/qt-project.org/imports"),
                              dir + QStringLiteral("/qt/qml")});
    // Absolute folders only, without QML_PLUGIN_PATH: for a qrc module Qt reads "." as the program's own folder.
    QStringList plugins;
    QDirIterator folders(dir + QStringLiteral("/qt/qml"), QDir::Dirs | QDir::NoDotAndDotDot, QDirIterator::Subdirectories);
    while (folders.hasNext())
        plugins << folders.next();
    engine.setPluginPathList(plugins);
#endif
    QObject::connect(&engine, &QQmlApplicationEngine::objectCreationFailed, &app, [] { QCoreApplication::exit(1); }, Qt::QueuedConnection);
    engine.setInitialProperties({{"crcr", QVariant::fromValue(&crcr)}, {"file", file}, {"problem", problem}});
    engine.loadFromModule("Crcr", "Main");
    return app.exec();
}
