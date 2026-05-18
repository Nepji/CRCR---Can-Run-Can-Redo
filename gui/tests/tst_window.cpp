#include "crcr_fixture.h"

#include <QFontMetricsF>
#include <QGuiApplication>
#include <QQmlApplicationEngine>
#include <QQmlContext>
#include <QQuickItem>
#include <QQuickWindow>

#include <cmath>

// The window with the real class and the fake, and `crcr-gui` itself as a child.
class TestWindow : public Fixture
{
    Q_OBJECT

    QScopedPointer<Crcr> crcr;
    QScopedPointer<QQmlApplicationEngine> engine;

    QQuickWindow *open(const QString &file, const QByteArray &lang, bool dark, QSize size)
    {
        qputenv("CRCR_LANG", lang);
        engine.reset();
        crcr.reset(new Crcr);
        engine.reset(new QQmlApplicationEngine);
        engine->setInitialProperties({{"crcr", QVariant::fromValue(crcr.data())}, {"file", file}, {"problem", ""}});
        engine->load(QUrl::fromLocalFile(QML_DIR "/Main.qml"));
        if (engine->rootObjects().isEmpty())
            return nullptr;
        auto *window = qobject_cast<QQuickWindow *>(engine->rootObjects().first());
        window->setProperty("dark", dark);
        window->resize(size);
        return window;
    }
    static QQuickItem *named(QQuickItem *item, const QString &name)
    {
        if (item->objectName() == name)
            return item;
        for (QQuickItem *child : item->childItems())
            if (QQuickItem *found = named(child, name))
                return found;
        return nullptr;
    }
    static QRectF place(QQuickItem *item) { return item->mapRectToScene({0, 0, item->width(), item->height()}); }
    static double luminance(const QColor &c)
    {
        const auto part = [](double v) { return v <= 0.04045 ? v / 12.92 : std::pow((v + 0.055) / 1.055, 2.4); };
        return 0.2126 * part(c.redF()) + 0.7152 * part(c.greenF()) + 0.0722 * part(c.blueF());
    }
    static double contrast(const QColor &a, const QColor &b)
    {
        const double x = luminance(a) + 0.05, y = luminance(b) + 0.05;
        return x > y ? x / y : y / x;
    }
    static QByteArray plan(const QString &file, const QString &engine, const QByteArray &limits, const QByteArray &access,
                           const QString &unit = "closed")
    {
        return "{\"v\":1,\"type\":\"plan\",\"file\":\"" + file.toUtf8() + "\",\"root\":\"/home/u/box\",\"unit\":\"" + unit.toUtf8() + "\",\"engine\":\""
            + engine.toUtf8() + "\",\"once\":false,\"limits\":" + limits + ",\"access\":" + access
            + ",\"warnings\":[{\"code\":\"clipboard\",\"args\":{}}]}\n";
    }

private slots:
    void init()
    {
        dir.reset(new QTemporaryDir);
        qputenv("FAKE_DIR", dir->path().toUtf8());
    }
    void cleanup()
    {
        engine.reset();
        crcr.reset();
    }

    // T-C8
    void pictures_data()
    {
        QTest::addColumn<QByteArray>("lang");
        QTest::addColumn<bool>("dark");
        QTest::addColumn<QSize>("size");
        QTest::addColumn<QByteArray>("answer");
        QTest::addColumn<double>("zoom");
        const QByteArray native = read(TESTS_DIR "/answers/plan-native.jsonl");
        const QString longName = "/home/u/box/closed/<b>Ігри</b>/" + QString("a very long folder name/").repeated(60)
            + QStringLiteral("photo.jpg%1.exe").arg(QString(60, ' ')) + QChar(0x202e);
        const QByteArray wine = plan(longName, "wine",
            "[{\"from\":\".\",\"name\":\"no-net\",\"via\":null},{\"from\":\"closed\",\"name\":\"no-share\",\"via\":\"quiet\"}]",
            "{\"path\":\"/home/u/Documents/<i>shared</i>\",\"mode\":\"rw\",\"inside\":\"/home/u/box/closed/in\"}");
        const QByteArray deep = plan("/home/u/box/a.exe", "wine",
            "[{\"from\":\".\",\"name\":\"no-net\",\"via\":null},{\"from\":\"" + QByteArray("a very long folder name/").repeated(60)
            + "in\",\"name\":\"no-share\",\"via\":null}]", "null", QString("a very long folder name/").repeated(60) + "in");
        const QByteArray refusal = read(TESTS_DIR "/answers/plan-outside.jsonl");
        const QSize full(760, 560), narrow(420, 560);
        QTest::newRow("ready-native") << QByteArray("en") << false << full << native << 1.0;
        QTest::newRow("ready-wine-long") << QByteArray("en") << false << full << wine << 1.0;
        QTest::newRow("ready-long-folder") << QByteArray("en") << false << full << deep << 1.0;
        QTest::newRow("refused") << QByteArray("en") << false << full << refusal << 1.0;
        QTest::newRow("uk-dark") << QByteArray("uk") << true << full << wine << 1.0;
        QTest::newRow("uk-420") << QByteArray("uk") << false << narrow << wine << 1.0;
        QTest::newRow("en-420-dark-refused") << QByteArray("en") << true << narrow << refusal << 1.0;
        QTest::newRow("uk-420x360-double-font") << QByteArray("uk") << false << QSize(420, 360) << wine << 2.0;
    }
    void pictures()
    {
        QFETCH(QByteArray, lang);
        QFETCH(bool, dark);
        QFETCH(QSize, size);
        QFETCH(QByteArray, answer);
        QFETCH(double, zoom);
        const QFont usual = QGuiApplication::font();
        QFont font = usual;
        font.setPointSizeF(usual.pointSizeF() * zoom);
        QGuiApplication::setFont(font);
        QTest::failOnWarning(QRegularExpression("."));
        put("plan", answer);
        put("engine", read(TESTS_DIR "/answers/engines.jsonl"));
        QQuickWindow *window = open("/home/u/box/ok.sh", lang, dark, size);
        QGuiApplication::setFont(usual);
        QVERIFY(window);
        QQuickItem *primary = named(window->contentItem(), "primary");
        QQuickItem *sheet = primary->parentItem()->parentItem();
        QTRY_VERIFY(sheet->property("phase") != "checking");
        QTest::qWait(100);
        const QImage picture = window->grabWindow();
        QDir().mkpath(PICTURES_DIR);
        QVERIFY(picture.save(QStringLiteral(PICTURES_DIR "/%1.png").arg(QTest::currentDataTag())));
        QCOMPARE(picture.size(), size);
        QSet<QRgb> colours;
        for (int x = 0; x < picture.width(); x += 3)
            for (int y = 0; y < picture.height(); y += 3)
                colours << picture.pixel(x, y);
        QVERIFY(colours.size() > 1);
        const QRectF inside{QPointF(), QSizeF(size)};
        QVERIFY(inside.contains(place(named(window->contentItem(), "leave"))));
        QVERIFY(inside.contains(place(primary)));
        // A long name must not push the limits out of sight.
        if (zoom == 1.0 && size.width() >= 720 && answer.contains("limits"))
            QVERIFY(place(named(window->contentItem(), "rows")).bottom() <= place(primary).top());
        // The end of the name, with its extension, is not under the footer.
        QVERIFY(place(named(window->contentItem(), "pathBox")).bottom() <= place(named(window->contentItem(), "leave")).top());
        QVERIFY(named(window->contentItem(), "pathBox")->height() <= 4 * QFontMetricsF(font).height() + 9);
    }

    void contrastOfThePalette()
    {
        put("plan", read(TESTS_DIR "/answers/plan-native.jsonl"));
        QQuickWindow *window = open("/f", "en", false, {760, 560});
        QVERIFY(window);
        for (const bool dark : {false, true}) {
            window->setProperty("dark", dark);
            QObject *palette = window->property("palette").value<QObject *>();
            QVERIFY(palette);
            const auto colour = [palette](const char *name) { return palette->property(name).value<QColor>(); };
            for (const char *ink : {"windowText", "text", "placeholderText", "brightText", "highlight"})
                for (const char *paper : {"window", "base"})
                    QVERIFY2(contrast(colour(ink), colour(paper)) >= 4.5, qPrintable(QString("%1 on %2").arg(ink, paper)));
            QVERIFY(contrast(colour("highlightedText"), colour("highlight")) >= 4.5);
        }
    }

    // T-C9
    void program_data()
    {
        QTest::addColumn<QByteArrayList>("arguments");
        QTest::addColumn<bool>("core");
        QTest::addColumn<QByteArray>("asked");
        QTest::newRow("no crcr") << QByteArrayList{"/x"} << false << QByteArray();
        QTest::newRow("no argument") << QByteArrayList() << true << QByteArray();
        QTest::newRow("two arguments") << QByteArrayList{"/a", "/b"} << true << QByteArray();
        QTest::newRow("not UTF-8") << QByteArrayList{"/a\xff"} << true << QByteArray();
        QTest::newRow("cut UTF-8") << QByteArrayList{"/a\xd0"} << true << QByteArray();
        QTest::newRow("relative") << QByteArrayList{"../a b"} << true << QByteArray("/../a b");
        for (const char *name : {"-platform", "-testability", "C:\\x.exe"})
            QTest::newRow(name) << QByteArrayList{name} << true << QByteArray('/' + QByteArray(name));
    }
    void program()
    {
        QFETCH(QByteArrayList, arguments);
        QFETCH(bool, core);
        QFETCH(QByteArray, asked);
        QVERIFY(QDir(dir->path()).mkpath("real") && QDir(dir->path()).mkpath("link") && QDir(dir->path()).mkpath("work"));
        QVERIFY(QFile::copy(GUI_PROGRAM, path("real/crcr-gui")));
        if (core)
            QVERIFY(QFile::copy(QCoreApplication::applicationDirPath() + "/crcr", path("real/crcr")));
        QVERIFY(QFile::link(path("real/crcr-gui"), path("link/crcr-gui")));
        put("plan", read(TESTS_DIR "/answers/plan-native.jsonl"));

        QProcess gui;
        gui.setWorkingDirectory(path("work"));
        // Through sh, so that bytes that are no text reach the program unchanged.
        QByteArray script = "exec \"$0\"";
        for (const QByteArray &argument : arguments)
            script += " \"$(printf '" + octal(argument) + "')\"";
        gui.start("/bin/sh", {"-c", QString::fromLatin1(script), path("link/crcr-gui")});
        QVERIFY(gui.waitForStarted());
        // Not QVERIFY2: its message is read even on success and would empty standard error.
        if (gui.waitForFinished(1000))
            QFAIL(gui.readAllStandardError().constData());
        const QByteArray work = QFile::encodeName(QFileInfo(path("work")).canonicalFilePath());
        if (asked.isEmpty())
            QVERIFY(!has("args"));
        else
            QCOMPARE(read(path("args")), QByteArray("--json\0run\0--plan\0", 18) + work + asked + '\0');
        gui.terminate();
        QVERIFY(gui.waitForFinished(5000));
        QCOMPARE(gui.readAllStandardError(), QByteArray());
    }

private:
    static QByteArray octal(const QByteArray &bytes)
    {
        QByteArray out;
        for (const char c : bytes)
            out += '\\' + QByteArray::number(uchar(c), 8).rightJustified(3, '0');
        return out;
    }
};

int main(int argc, char *argv[])
{
    QGuiApplication app(argc, argv);
    QQuickWindow::setGraphicsApi(QSGRendererInterface::Software);
    app.setQuitOnLastWindowClosed(false);
    TestWindow test;
    return QTest::qExec(&test, argc, argv);
}

#include "tst_window.moc"
