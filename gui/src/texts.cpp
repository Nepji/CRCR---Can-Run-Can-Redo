#include "texts.h"

#include <QFile>
#include <QJsonDocument>
#include <QStringDecoder>
#include <QStringList>

static bool isUnsafe(char16_t c)
{
    return c < 0x20 || (c >= 0x7f && c <= 0x9f) || c == 0x61c || c == 0x200e || c == 0x200f
        || (c >= 0x2028 && c <= 0x202e) || (c >= 0x2066 && c <= 0x2069);
}

static QString byte(uint value)
{
    return QStringLiteral("\\x%1").arg(value, 2, 16, QLatin1Char('0'));
}

static QString escaped(const QString &value)
{
    QString out;
    for (const QChar c : value) {
        if (!isUnsafe(c.unicode()))
            out += c;
        else if (c.unicode() < 0x80)
            out += byte(c.unicode());
        else
            out += QStringLiteral("\\u{%1}").arg(uint(c.unicode()), 0, 16);
    }
    return out;
}

// A run of escaped high bytes is canonical only if no part of it is UTF-8.
static bool holdsUtf8(const QByteArray &run)
{
    for (qsizetype i = 0; i < run.size(); ++i) {
        for (qsizetype n = 2; n <= 4 && i + n <= run.size(); ++n) {
            QStringDecoder utf8(QStringDecoder::Utf8, QStringDecoder::Flag::Stateless);
            const QString unused = utf8(run.mid(i, n));
            if (!utf8.hasError())
                return true;
        }
    }
    return false;
}

// The `%XX` form of ADR 3.1, shown; false if the value is not in the one canonical form.
static bool showPath(const QString &value, QString &out)
{
    QString literal;
    QByteArray high;
    const auto endRun = [&] {
        if (holdsUtf8(high))
            return false;
        for (const char c : std::as_const(high))
            out += byte(uchar(c));
        high.clear();
        return true;
    };
    for (qsizetype i = 0; i < value.size(); ++i) {
        const char16_t c = value[i].unicode();
        if (c != u'%') {
            if (c < 0x20 || c == 0x7f || !endRun())
                return false;
            out += escaped(value.mid(i, 1));
            continue;
        }
        const QString hex = value.mid(i + 1, 2);
        const uint code = hex.toUInt(nullptr, 16);
        if (hex != QStringLiteral("%1").arg(code, 2, 16, QLatin1Char('0')).toUpper())
            return false;
        i += 2;
        if (code >= 0x80) {
            high += char(code);
        } else if ((code == '%' || (code > 0 && code < 0x20) || code == 0x7f) && endRun()) {
            out += code == '%' ? QStringLiteral("%") : byte(code);
        } else {
            return false;
        }
    }
    return endRun();
}

QString texts::shown(const QString &value, bool isPath)
{
    QString out;
    return isPath && showPath(value, out) ? out : escaped(value);
}

QString texts::encode(const QString &path)
{
    QString out;
    for (const QChar c : path) {
        const char16_t u = c.unicode();
        if (u == u'%' || u < 0x20 || u == 0x7f)
            out += QStringLiteral("%%1").arg(uint(u), 2, 16, QLatin1Char('0')).toUpper();
        else
            out += c;
    }
    return out;
}

// `CRCR_LANG`, else the message locale, as `crcr` chooses (ADR 3.4).
QJsonObject texts::catalogue()
{
    QByteArray lang = qgetenv("CRCR_LANG");
    if (lang != "en" && lang != "uk") {
        QByteArray locale;
        for (const char *name : {"LC_ALL", "LC_MESSAGES", "LANG"}) {
            locale = qgetenv(name);
            if (!locale.isEmpty())
                break;
        }
        const QByteArray first = locale.replace('.', '_').replace('@', '_').split('_').first();
        lang = first == "uk" ? "uk" : "en";
    }
    QFile file(QStringLiteral(":/texts/%1.json").arg(QString::fromLatin1(lang)));
    if (!file.open(QIODevice::ReadOnly))
        return {};
    return QJsonDocument::fromJson(file.readAll()).object();
}

QString texts::text(const QJsonObject &catalogue, const QString &code, const QVariantMap &args)
{
    static const QStringList pathPlaces{"file", "files", "folder", "folders", "parent", "parents",
                                        "path", "program", "programs", "root"};
    if (!catalogue.contains(code))
        return shown(code, false);
    // One pass over the template: a filled-in value is never looked at again.
    const QStringList parts = catalogue.value(code).toString().split(u'{');
    QString filled = parts.first();
    for (const QString &part : parts.mid(1)) {
        const qsizetype end = part.indexOf(u'}');
        const QString name = part.left(end);
        if (end < 0 || !args.contains(name)) {
            filled += u'{' + part;
            continue;
        }
        QString value = shown(args.value(name).toString(), pathPlaces.contains(name));
        const QString after = part.mid(end + 1);
        // A command to copy: the value must not end the quoting.
        if (filled.endsWith(u'\'') && after.startsWith(u'\''))
            value.replace(u'\'', QStringLiteral("'\\''"));
        filled += value + after;
    }
    return filled;
}
