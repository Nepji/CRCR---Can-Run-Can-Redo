#pragma once
#include "crcr.h"

#include <QtCore>
#include <QtTest>

#include <signal.h>

// What the tests share: the folder that steers the fake, and a record of the signals.
static QByteArray read(const QString &path)
{
    QFile file(path);
    return file.open(QIODevice::ReadOnly) ? file.readAll() : QByteArray();
}

static QList<QJsonObject> objects(const QByteArray &lines)
{
    QList<QJsonObject> list;
    for (const QByteArray &line : lines.split('\n'))
        if (!line.isEmpty())
            list << QJsonDocument::fromJson(line).object();
    return list;
}

// Everything a Crcr emits, in order.
struct Log
{
    explicit Log(Crcr &crcr)
    {
        QObject::connect(&crcr, &Crcr::event, &crcr, [this](const QJsonObject &json) { events << json; });
        QObject::connect(&crcr, &Crcr::finished, &crcr, [this] { ++finished; eventsAtFinish = events.size(); });
    }
    QList<QJsonObject> events;
    int finished = 0;
    qsizetype eventsAtFinish = 0;
};

class Fixture : public QObject
{
protected:
    QScopedPointer<QTemporaryDir> dir;

    QString path(const QString &name) const { return dir->filePath(name); }
    void put(const QString &name, const QByteArray &data = {})
    {
        QFile file(path(name));
        QVERIFY(file.open(QIODevice::WriteOnly));
        file.write(data);
    }
    bool has(const QString &name) const { return QFile::exists(path(name)); }
    int pid() const { return read(path("pid")).toInt(); }
    static bool alive(int pid) { return pid > 0 && ::kill(pid, 0) == 0; }
    QStringList received() const
    {
        QStringList list;
        for (const QByteArray &one : read(path("args")).split('\0'))
            list << QString::fromUtf8(one);
        list.removeLast();
        return list;
    }
    // Blocks without the event loop, so what the fake wrote stays unread.
    bool written() const
    {
        for (int i = 0; i < 500 && !has("pid"); ++i)
            QThread::msleep(10);
        return has("pid");
    }
    static void checkNoAnswer(const Log &log)
    {
        QCOMPARE(log.events.size(), 1 + (log.events.value(0).value("type") == "started"));
        const QJsonObject last = log.events.last();
        QCOMPARE(last.value("v").toInt(), 1);
        QCOMPARE(last.value("type").toString(), "refused");
        QCOMPARE(last.value("code").toString(), "io_failed");
        QCOMPARE(last.value("args").toObject(), (QJsonObject{{"path", "crcr"}, {"reason", "no answer"}}));
        QCOMPARE(log.eventsAtFinish, log.events.size());
    }

    void sent(Log &log, const QStringList &expected) const
    {
        QTRY_COMPARE(log.finished, 1);
        QCOMPARE(received(), expected);
        QCOMPARE(read(path("cwd")), "/");
        log.finished = 0;
    }
};
