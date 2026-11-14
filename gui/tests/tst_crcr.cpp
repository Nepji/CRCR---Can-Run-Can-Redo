#include "crcr_fixture.h"

class TestCrcr : public Fixture
{
    Q_OBJECT

private slots:
    void init()
    {
        dir.reset(new QTemporaryDir);
        qputenv("FAKE_DIR", dir->path().toUtf8());
        QTest::failOnWarning(QRegularExpression("."));
    }

    void cleanup() { QFile::remove(path("wait")); }

    void arguments_data()
    {
        QTest::addColumn<QString>("file");
        const char *names[] = {"/a b", "/a'b", "/a\"b", "/$(x)", "/a;b", "/a\nb", "-platform", "C:\\x.exe", "/Ігри/100%.exe"};
        for (const char *name : names)
            QTest::newRow(name) << QString::fromUtf8(name);
    }

    // T-C1
    void arguments()
    {
        QFETCH(QString, file);
        const QString engine = "proton:Proton - Experimental";
        Crcr crcr;
        Log log(crcr);
        crcr.plan(file, "", false);
        sent(log, {"--json", "run", "--plan", file});
        crcr.plan(file, engine, true);
        sent(log, {"--json", "run", "--plan", "--engine", engine, "--once", file});
        crcr.start(file, "", false, "x");
        sent(log, {"--json", "run", "--expect", "x", file});
        crcr.start(file, engine, true, "x");
        sent(log, {"--json", "run", "--engine", engine, "--once", "--expect", "x", file});
        crcr.open(file);
        sent(log, {"--json", "open", file});
        crcr.engines();
        sent(log, {"--json", "engine", "--list"});
    }

    // The text goes back byte for byte; an empty one is still sent, so that nothing starts unchecked.
    void expectIsHandedBack()
    {
        const QString expect = QString::fromUtf8("Ж 𝄞 \\\" \\\\ %25 \uFEFF .");
        const QJsonObject plan{{"v", 1}, {"type", "plan"}, {"limits", QJsonArray()},
            {"warnings", QJsonArray()}, {"expect", expect}};
        put("plan", QJsonDocument(plan).toJson(QJsonDocument::Compact) + "\n");
        Crcr crcr;
        Log log(crcr);
        crcr.plan("/f", "", false);
        QTRY_COMPARE(log.finished, 1);
        crcr.start("/f", "", false, log.events.first().value("expect").toString());
        QTRY_COMPARE(log.finished, 2);
        QVERIFY(read(path("args")).contains(QByteArray("--expect") + '\0' + expect.toUtf8() + '\0'));
        crcr.start("/f", "", false, "");
        QTRY_COMPARE(log.finished, 3);
        QCOMPARE(received(), (QStringList{"--json", "run", "--expect", "", "/f"}));
    }

    // T-C2
    void realAnswers_data()
    {
        QTest::addColumn<QString>("name");
        const QStringList names = QDir(TESTS_DIR "/answers").entryList({"*.jsonl"});
        QCOMPARE(names.size(), 13);
        for (const QString &name : names)
            QTest::newRow(qPrintable(name)) << name;
    }

    void realAnswers()
    {
        QFETCH(QString, name);
        const QByteArray answer = read(TESTS_DIR "/answers/" + name);
        const QString kind = name.section(QRegularExpression("[-.]"), 0, 0);
        put(kind == "engines" ? "engine" : kind, answer);
        Crcr crcr;
        Log log(crcr);
        if (kind == "plan")
            crcr.plan("/f", "", false);
        else if (kind == "run")
            crcr.start("/f", "", false, "x");
        else if (kind == "open")
            crcr.open("/f");
        else
            crcr.engines();
        QTRY_COMPARE(log.finished, 1);
        QCOMPARE(log.events, objects(answer));
        QCOMPARE(log.eventsAtFinish, log.events.size());
    }

    void junkIsSkipped()
    {
        put("plan", "junk\n[1]\n\n{\"v\":2,\"type\":\"plan\",\"limits\":[],\"warnings\":[]}\n{\"type\":\"plan\",\"limits\":[],\"warnings\":[]}\n{\"v\":1,\"type\":\"plan\",\"limits\":[],\"warnings\":[]}");
        Crcr crcr;
        Log log(crcr);
        crcr.plan("/f", "", false);
        QTRY_COMPARE(log.finished, 1);
        QCOMPARE(log.events, QList<QJsonObject>({{{"v", 1}, {"type", "plan"}, {"limits", QJsonArray()}, {"warnings", QJsonArray()}}}));
    }

    // T-C3
    void noAnswer_data()
    {
        QTest::addColumn<QByteArray>("answer");
        QTest::addColumn<bool>("crash");
        QTest::newRow("empty") << QByteArray() << false;
        QTest::newRow("junk") << QByteArray("junk\n{\"v\":2,\"type\":\"exited\"}\n") << false;
        QTest::newRow("killed") << QByteArray() << true;
        QTest::newRow("refused without args") << QByteArray("{\"v\":1,\"type\":\"refused\",\"code\":\"busy\"}\n") << false;
        QTest::newRow("plan without lists") << QByteArray("{\"v\":1,\"type\":\"plan\",\"warnings\":[]}\n") << false;
        QTest::newRow("started only") << QByteArray("{\"v\":1,\"type\":\"started\"}\n") << false;
    }

    void noAnswer()
    {
        QFETCH(QByteArray, answer);
        QFETCH(bool, crash);
        const bool planning = answer.contains("\"plan\"");
        put(planning ? "plan" : "run", answer);
        if (crash)
            put("crash");
        Crcr crcr;
        Log log(crcr);
        if (planning)
            crcr.plan("/f", "", false);
        else
            crcr.start("/f", "", false, "x");
        QTRY_COMPARE(log.finished, 1);
        checkNoAnswer(log);
    }

    void silentIsLimited()
    {
        put("wait");
        put("stubborn");
        Crcr crcr(300);
        Log log(crcr);
        crcr.plan("/f", "", false);
        QTRY_COMPARE_WITH_TIMEOUT(log.finished, 1, 2000);
        checkNoAnswer(log);
        QVERIFY(!alive(pid()));
        log.events.clear();
        crcr.engines();
        QTRY_COMPARE_WITH_TIMEOUT(log.finished, 2, 2000);
        checkNoAnswer(log);
    }

    void startIsNotLimited()
    {
        put("wait");
        Crcr crcr(100);
        Log log(crcr);
        crcr.start("/f", "", false, "x");
        QVERIFY(written());
        QTest::qWait(400);
        QCOMPARE(log.finished, 0);
        QVERIFY(alive(pid()));
    }

    // T-C4
    void missing()
    {
        const QString program = QCoreApplication::applicationDirPath() + "/crcr";
        QVERIFY(QFile::rename(program, program + ".off"));
        const auto back = qScopeGuard([&] { QFile::rename(program + ".off", program); });
        Crcr crcr;
        Log log(crcr);
        crcr.plan("/f", "", false);
        QTRY_COMPARE(log.finished, 1);
        QCOMPARE(log.events.size(), 1);
        QCOMPARE(log.eventsAtFinish, 1);
        const QJsonObject json = log.events.first();
        QCOMPARE(json.value("type").toString(), "refused");
        QCOMPARE(json.value("code").toString(), "gui_no_core");
        QVERIFY(crcr.text("gui_no_core", json.value("args").toObject().toVariantMap()).contains(program));
    }

    // T-C5
    void newestWins()
    {
        put("plan", "{\"v\":1,\"type\":\"plan\",\"limits\":[],\"warnings\":[],\"unit\":\"old\"}\n");
        put("wait");
        Crcr crcr;
        Log log(crcr);
        crcr.plan("/f", "", false);
        QVERIFY(written());
        const int old = pid();
        QFile::remove(path("wait"));
        put("plan", "{\"v\":1,\"type\":\"plan\",\"limits\":[],\"warnings\":[],\"unit\":\"new\"}\n");
        crcr.plan("/f", "", true);
        QTRY_COMPARE(log.finished, 1);
        QTRY_VERIFY(!alive(old));
        QTest::qWait(100);
        QCOMPARE(log.finished, 1);
        QCOMPARE(log.events.size(), 1);
        QCOMPARE(log.events.first().value("unit").toString(), "new");
    }

    // The sheet asks again from inside a signal.
    void callFromEvent()
    {
        put("plan", "{\"v\":1,\"type\":\"plan\",\"limits\":[],\"warnings\":[]}\n{\"v\":1,\"type\":\"warning\"}\n");
        put("engine", "{\"v\":1,\"type\":\"result\"}\n");
        Crcr crcr;
        Log log(crcr);
        connect(&crcr, &Crcr::event, &crcr, [&](const QJsonObject &json) {
            if (json.value("type") == "plan")
                crcr.engines();
        });
        crcr.plan("/f", "", false);
        QTRY_COMPARE(log.finished, 1);
        QTest::qWait(100);
        QCOMPARE(log.finished, 1);
        QCOMPARE(log.events.size(), 2);
        QCOMPARE(log.events.last().value("type").toString(), "result");
    }

    void startIsNotReplaced()
    {
        put("run", "{\"v\":1,\"type\":\"started\"}\n");
        put("wait");
        Crcr crcr;
        Log log(crcr);
        crcr.start("/f", "", false, "x");
        QTRY_COMPARE(log.events.size(), 1);
        const QStringList first = received();
        crcr.plan("/g", "", false);
        crcr.engines();
        crcr.open("/g");
        crcr.start("/g", "", false, "x");
        QTest::qWait(200);
        QCOMPARE(received(), first);
        QCOMPARE(log.finished, 0);
    }

    // After the last word a child that has not exited yet no longer blocks.
    void answeredStartIsReplaced()
    {
        put("run", "{\"v\":1,\"type\":\"refused\",\"code\":\"busy\",\"args\":{}}\n");
        put("plan", "{\"v\":1,\"type\":\"plan\",\"limits\":[],\"warnings\":[]}\n");
        put("wait");
        Crcr crcr;
        Log log(crcr);
        crcr.start("/f", "", false, "x");
        QTRY_COMPARE(log.events.size(), 1);
        const int old = pid();
        crcr.plan("/f", "", false);
        QTRY_COMPARE(log.events.size(), 2);
        QVERIFY(alive(old));
    }

    // T-C6
    void cancelBeforeStarted_data()
    {
        QTest::addColumn<bool>("stubborn");
        QTest::newRow("ends on SIGTERM") << false;
        QTest::newRow("killed after 3 s") << true;
    }

    void cancelBeforeStarted()
    {
        QFETCH(bool, stubborn);
        put("wait");
        if (stubborn)
            put("stubborn");
        Crcr crcr;
        Log log(crcr);
        crcr.start("/f", "", false, "x");
        QVERIFY(written());
        QElapsedTimer timer;
        timer.start();
        crcr.cancel();
        QTRY_COMPARE_WITH_TIMEOUT(log.finished, 1, 5000);
        QVERIFY(stubborn ? timer.elapsed() > 2800 : timer.elapsed() < 2000);
        QVERIFY(!alive(pid()));
        QVERIFY(log.events.isEmpty());
    }

    void cancelAfterStarted()
    {
        put("run", "{\"v\":1,\"type\":\"started\"}\n");
        put("wait");
        Crcr crcr;
        Log log(crcr);
        crcr.start("/f", "", false, "x");
        QTRY_COMPARE(log.events.size(), 1);
        crcr.cancel();
        QTest::qWait(200);
        QCOMPARE(log.finished, 0);
        QVERIFY(alive(pid()));
    }

    void deletingDoesNotBlock_data()
    {
        QTest::addColumn<bool>("run");
        QTest::newRow("plan is ended") << false;
        QTest::newRow("program goes on") << true;
    }

    void deletingDoesNotBlock()
    {
        QFETCH(bool, run);
        put("run", "{\"v\":1,\"type\":\"started\"}\n");
        put("wait");
        if (!run)
            put("stubborn");
        auto crcr = std::make_unique<Crcr>();
        Log log(*crcr);
        if (run)
            crcr->start("/f", "", false, "x");
        else
            crcr->plan("/f", "", false);
        QVERIFY(written());
        if (run)
            QTRY_COMPARE(log.events.size(), 1);
        const int child = pid();
        QElapsedTimer timer;
        timer.start();
        crcr.reset();
        QVERIFY(timer.elapsed() < 500);
        QTest::qWait(200);
        QCOMPARE(alive(child), run);
    }

    void foundBesideTheRealProgram()
    {
        put("engine", "{\"v\":1,\"type\":\"result\"}\n");
        QVERIFY(QFile::link(QCoreApplication::applicationFilePath(), path("crcr-gui")));
        QProcess linked;
        linked.start(path("crcr-gui"), {"--linked"});
        QVERIFY(linked.waitForFinished(10000));
        QCOMPARE(objects(linked.readAllStandardOutput()), QList<QJsonObject>({{{"v", 1}, {"type", "result"}}}));
    }

    // T-C7
    void vectors()
    {
        const QJsonObject all = QJsonDocument::fromJson(read(TESTS_DIR "/names.json")).object();
        qputenv("CRCR_LANG", "en");
        const Crcr crcr;
        QVERIFY(all.value("shown").toArray().size() > 20);
        for (const QJsonValue &value : all.value("shown").toArray()) {
            const QJsonObject one = value.toObject();
            QCOMPARE(crcr.shown(one.value("in").toString(), one.value("path").toBool()), one.value("out").toString());
        }
        QVERIFY(all.value("text").toArray().size() > 5);
        for (const QJsonValue &value : all.value("text").toArray()) {
            const QJsonObject one = value.toObject();
            const QString text = crcr.text(one.value("code").toString(), one.value("args").toObject().toVariantMap());
            QVERIFY2(text.startsWith(one.value("begins").toString()), qPrintable(text));
            for (const QJsonValue &part : one.value("has").toArray())
                QVERIFY2(text.contains(part.toString()), qPrintable(text));
            for (const QJsonValue &part : one.value("lacks").toArray())
                QVERIFY2(!text.contains(part.toString()), qPrintable(text));
        }
    }

    void language()
    {
        const QJsonObject all = QJsonDocument::fromJson(read(TESTS_DIR "/names.json")).object();
        QVERIFY(all.value("language").toArray().size() > 5);
        for (const char *name : {"LC_ALL", "LC_MESSAGES"})
            qputenv(name, "");
        for (const QJsonValue &value : all.value("language").toArray()) {
            const QJsonObject one = value.toObject();
            qputenv("CRCR_LANG", one.value("var").toString().toUtf8());
            qputenv("LANG", one.value("locale").toString().toUtf8());
            const bool uk = one.value("lang") == "uk";
            QCOMPARE(Crcr().text("gui_cancel"), uk ? QString::fromUtf8("Скасувати") : QString("Cancel"));
        }
    }
};

int main(int argc, char *argv[])
{
    QCoreApplication app(argc, argv);
    // The second half of foundBesideTheRealProgram.
    if (app.arguments().value(1) == "--linked") {
        Crcr crcr;
        QObject::connect(&crcr, &Crcr::event, &app, [](const QJsonObject &json) {
            QTextStream(stdout) << QJsonDocument(json).toJson(QJsonDocument::Compact) << '\n';
        });
        QObject::connect(&crcr, &Crcr::finished, &app, &QCoreApplication::quit);
        crcr.engines();
        return app.exec();
    }
    TestCrcr test;
    return QTest::qExec(&test, argc, argv);
}

#include "tst_crcr.moc"
