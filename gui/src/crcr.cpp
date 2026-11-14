#include "crcr.h"
#include "texts.h"

#include <QCoreApplication>
#include <QJsonDocument>

Crcr::Crcr(int limitMs) : m_catalogue(texts::catalogue())
{
    m_limit.setSingleShot(true);
    m_limit.setInterval(limitMs);
    connect(&m_limit, &QTimer::timeout, this, [this] { m_child->kill(); });
}

Crcr::~Crcr()
{
    // A started program goes on with its client; anything else is ended.
    if (m_child && !m_started && !m_answered)
        m_child->kill();
}

void Crcr::plan(const QString &file, const QString &engine, bool once)
{
    QStringList arguments{"--json", "run", "--plan"};
    if (!engine.isEmpty())
        arguments << "--engine" << engine;
    if (once)
        arguments << "--once";
    call(Plan, arguments << file);
}

void Crcr::start(const QString &file, const QString &engine, bool once, const QString &expect)
{
    QStringList arguments{"--json", "run"};
    if (!engine.isEmpty())
        arguments << "--engine" << engine;
    if (once)
        arguments << "--once";
    call(Start, arguments << "--expect" << expect << file);
}

void Crcr::open(const QString &file)
{
    call(Open, {"--json", "open", file});
}

void Crcr::engines()
{
    call(Engines, {"--json", "engine", "--list"});
}

void Crcr::call(Kind kind, const QStringList &arguments)
{
    if (m_child) {
        if (!m_answered && (m_kind == Start || m_kind == Open))
            return;
        // read() and end() ignore a child that is no longer m_child.
        if (!m_answered)
            m_child->kill();
    }
    QProcess *child = new QProcess;
    m_child = child;
    m_kind = kind;
    m_started = m_answered = m_cancelled = false;

    child->setProgram(QCoreApplication::applicationDirPath() + "/crcr");
    child->setArguments(arguments);
    child->setWorkingDirectory("/");
    child->setStandardInputFile(QProcess::nullDevice());
    child->setStandardErrorFile(QProcess::nullDevice());
    connect(child, &QProcess::readyReadStandardOutput, this, [this, child] { read(child, false); });
    connect(child, &QProcess::finished, this, [this, child] { end(child); });
    // Queued: no signal of ours may leave from inside the call.
    connect(child, &QProcess::errorOccurred, this, [this, child](QProcess::ProcessError error) {
        if (error != QProcess::FailedToStart) // every other error is followed by finished
            return;
        child->deleteLater();
        if (child != m_child)
            return;
        m_answered = true;
        refuse("gui_no_core", {{"path", texts::encode(child->program())}});
        end(child);
    }, Qt::QueuedConnection);
    connect(child, &QProcess::finished, child, &QObject::deleteLater);

    if (kind == Plan || kind == Engines)
        m_limit.start();
    else
        m_limit.stop();
    child->start();
}

void Crcr::cancel()
{
    if (!m_child || m_started)
        return;
    m_cancelled = true;
    QProcess *child = m_child;
    child->terminate();
    QTimer::singleShot(3000, child, [this, child] {
        // `started` may have been on its way; then the program has the signal and may be saving.
        if (child != m_child || !m_started)
            child->kill();
    });
}

void Crcr::read(QProcess *child, bool all)
{
    // Checked each turn: a slot of event() may have made a new call.
    while (child == m_child && (child->canReadLine() || (all && !child->atEnd()))) {
        const QJsonObject json = QJsonDocument::fromJson(child->readLine()).object();
        if (json.value("v").toInt() != 1)
            continue;
        const QString type = json.value("type").toString();
        // An answer the sheet cannot show is no answer.
        if ((type == "refused" && !json.value("args").isObject())
            || (type == "plan" && !(json.value("limits").isArray() && json.value("warnings").isArray())))
            continue;
        const bool last = type == "refused"
            || type == (m_kind == Plan ? "plan" : m_kind == Engines ? "result" : "exited");
        m_started = m_started || type == "started";
        m_answered = m_answered || last;
        emit event(json);
    }
}

void Crcr::end(QProcess *child)
{
    read(child, true);
    if (child == m_child && !m_answered && !m_cancelled) {
        m_answered = true;
        refuse("io_failed", {{"path", "crcr"}, {"reason", "no answer"}});
    }
    if (child != m_child)
        return;
    m_child = nullptr;
    m_limit.stop();
    emit finished();
}

void Crcr::refuse(const QString &code, const QJsonObject &args)
{
    emit event({{"v", 1}, {"type", "refused"}, {"code", code}, {"args", args}});
}

QString Crcr::text(const QString &code, const QVariantMap &args) const
{
    return texts::text(m_catalogue, code, args);
}

QString Crcr::shown(const QString &value, bool isPath) const
{
    return texts::shown(value, isPath);
}
