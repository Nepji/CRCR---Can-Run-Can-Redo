#pragma once
#include <QJsonObject>
#include <QObject>
#include <QtQml/qqmlregistration.h>

// Only calls /usr/bin/crcr; decides and stores nothing.
class Crcr : public QObject
{
    Q_OBJECT
    QML_ELEMENT
public:
    using QObject::QObject;
    Q_INVOKABLE void plan(const QString &file, const QString &engine, bool once);
    Q_INVOKABLE void start(const QString &file, const QString &engine, bool once);
    Q_INVOKABLE void open(const QString &file);
signals:
    void event(const QJsonObject &json);
    void finished();
};
