#pragma once
#include <QJsonObject>
#include <QString>
#include <QVariantMap>

// The catalogue of `crcr` and its rules for filling and showing (src/texts.rs, src/names.rs).
namespace texts {
QJsonObject catalogue();
QString shown(const QString &value, bool isPath);
QString text(const QJsonObject &catalogue, const QString &code, const QVariantMap &args);
QString encode(const QString &path);
}
