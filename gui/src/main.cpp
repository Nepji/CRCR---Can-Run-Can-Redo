#include "crcr.h"

#include <QDir>
#include <QGuiApplication>
#include <QQmlApplicationEngine>
#include <QQuickWindow>
#include <QStringDecoder>

#include <filesystem>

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

    // Qt must never read a file name as one of its own options.
    int one = 1;
    QGuiApplication app(one, argv);
    // Drawn by the processor: a broken driver cannot stop a still window.
    QQuickWindow::setGraphicsApi(QSGRendererInterface::Software);
    app.setQuitOnLastWindowClosed(false);

    Crcr crcr;
    QQmlApplicationEngine engine;
    QObject::connect(&engine, &QQmlApplicationEngine::objectCreationFailed, &app, [] { QCoreApplication::exit(1); }, Qt::QueuedConnection);
    engine.setInitialProperties({{"crcr", QVariant::fromValue(&crcr)}, {"file", file}, {"problem", problem}});
    engine.loadFromModule("Crcr", "Main");
    return app.exec();
}
