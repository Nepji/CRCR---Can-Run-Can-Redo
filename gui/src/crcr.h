#pragma once
#include <QJsonObject>
#include <QObject>
#include <QProcess>
#include <QTimer>
#include <QVariantMap>

// Only calls the `crcr` beside this program; decides and stores nothing.
class Crcr : public QObject
{
    Q_OBJECT
public:
    // limitMs: how long `plan` and `engines` may take; only tests change it.
    explicit Crcr(int limitMs = 10000);
    ~Crcr() override;
    Q_INVOKABLE void plan(const QString &file, const QString &engine, bool once);
    Q_INVOKABLE void start(const QString &file, const QString &engine, bool once, const QString &expect);
    Q_INVOKABLE void open(const QString &file);
    Q_INVOKABLE void engines();
    Q_INVOKABLE void cancel();
    Q_INVOKABLE QString text(const QString &code, const QVariantMap &args = {}) const;
    Q_INVOKABLE QString shown(const QString &value, bool isPath) const;
signals:
    void event(const QJsonObject &json);
    void finished();

private:
    enum Kind { Plan, Start, Open, Engines };
    void call(Kind kind, const QStringList &arguments);
    void read(QProcess *child, bool all);
    void end(QProcess *child);
    void refuse(const QString &code, const QJsonObject &args);

    const QJsonObject m_catalogue;
    QTimer m_limit;
    // No parent: a QProcess destroyed while it runs blocks and kills; each deletes itself instead.
    QProcess *m_child = nullptr;
    Kind m_kind = Plan;
    bool m_started = false;
    bool m_answered = false;
    bool m_cancelled = false;
};
