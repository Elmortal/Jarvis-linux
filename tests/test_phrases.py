from datetime import datetime

import pytest

from jarvis.nlu import Phrase, parse_time, split_wake

# фраза → команды по порядку, со значением первого слота через двоеточие
PHRASES = """
открой ютуб = open:YouTube
открой телеграм = open:org.telegram.desktop
аткрой фай фокс = open:firefox
запусти доту = open:steam-570
открой контру = open:steam-730
запусти ведьмака = open:steam-292030
открой ютуб и телеграм и запусти доту = open:YouTube open:org.telegram.desktop open:steam-570
включи ютуб потом сделай погромче и сверни окно = open:YouTube volume.up window.minimize
открой ютуб и сделай громкость 30 = open:YouTube volume.set:30
сделай громкость тридцать процентов = volume.set:30
громкость на двадцать пять = volume.set:25
сделай громкасть 40 = volume.set:40
делай погромче = volume.up
сделай потише на двадцать = volume.down:20
выключи звук = volume.mute
включи музыку = media.music
следующий трек = media.next
перемотай на полторы минуты = media.forward:90
найди в интернете рецепт борща и компота = search:рецепт борща и компота
что такое чёрная дыра = search:чёрная дыра
закрой файрфокс = close.app:firefox
выключи дискорд = close.app:discord
закрой ютуб = close.site:YouTube
второй рабочий стол = desktop.number:2
выключи компьютер = power.off
выключи компьютер через час = power.off_later:3600
напечатай Привет, как дела? Жду в 5 часов. = type:Привет, как дела? Жду в 5 часов.
таймер на десять минут = timer:600
поставь таймер на полчаса = timer:1800
напомни через двадцать минут выключить духовку = reminder.in:1200
через час и двадцать минут напомни что пора спать = reminder.in:4800
напомни позвонить маме через полтора часа = reminder.in:позвонить маме
запиши купить молоко и хлеб = note.add:купить молоко и хлеб
напиши пете привет я опаздываю = telegram:Петя
сколько будет пятнадцать умножить на четыре = calc:60
посчитай 20 процентов от 3500 = calc:700
сто двадцать пять разделить на пять = calc:25
подскажи который час = info.time
скажи пожалуйста какая погода = info.weather
какая будет погода завтра в казани = info.weather_tomorrow:казани
игровой режим = game-mode
переключи звук на колонки = sound.output:колонки
включи наушники = sound.known:наушники
включи наушники и открой ютуб = sound.known:наушники open:YouTube
смени устройство звука = sound.next
куда идёт звук = sound.outputs
включи звук = volume.unmute
запиши макрос = macro.start
запиши макрос вход в игру = macro.start:вход в игру
запиши купить хлеб = note.add:купить хлеб
стоп запись = macro.finish
останови запись макроса = macro.finish
останови запись = obs.record_stop
начни запись = obs.record_start
повтори макрос = macro.last
стоп макрос = macro.stop
вставь = edit.paste
вставь предыдущее = clipboard.previous
вставь третье скопированное = clipboard.paste:3
очисти историю буфера = clipboard.clear
открой горячие клавиши = hotkeys.page
стоп = cancel
сколько лет пушкину =
напиши код на питоне =
открой что-нибудь непонятное =
"""


@pytest.mark.parametrize("line", [x for x in PHRASES.splitlines() if x])
def test_phrase(a, line):
    text, _, want = line.partition(" =")
    got = []
    for m in a.matcher.parse(Phrase.parse(text)):
        first = next(iter(m.slots.values()), None)
        value = getattr(first, "id", None) or (first.get("name") if isinstance(first, dict) else first)
        got.append(m.command.id + (f":{value}" if first is not None else ""))
    assert " ".join(got) == want.strip()


@pytest.mark.parametrize("text, rest", [
    ("джарвис открой ютуб", "открой ютуб"),
    ("Джарвис, который час?", "который час?"),
    ("чарльз выключи компьютер", "выключи компьютер"),
    ("джарвис", ""),
])
def test_wake(text, rest):
    ok, tail = split_wake(text, ["джарвис"])
    assert ok and tail.strip() == rest


@pytest.mark.parametrize("text", ["сегодня хорошая погода пойдём гулять", "жара на улице", "сервис закрыт"])
def test_not_wake(text):
    assert not split_wake(text, ["джарвис"])[0]


# Так настоящие модели услышали «Джарвис» в четырёх голосах (tests/speech_report.py)
@pytest.mark.parametrize("heard", ["джералд", "жарвист", "джарст", "жарл", "шервис", "жарляс", "шарис", "жарриз", "жарли", "джерри", "жервес", "шервиз", "джарлиз", "дявис", "джарлз"])
def test_name_heard_badly_works_with_a_command(a, heard):
    assert a.addressed(f"{heard} сделай погромче") == (True, "сделай погромче")
    assert a.addressed(f"{heard} пойдём гулять в парк") == (False, f"{heard} пойдём гулять в парк")


@pytest.mark.parametrize("text", [
    "дима сделай погромче", "маша открой окно", "жена просила сделать погромче", "давай сделаем погромче", "даша включи музыку", "дай сюда закрой окно",
    "папа который час", "денис включи музыку", "давид открой ютуб", "жанна сделай потише", "дарья закрой окно", "жора который час", "сервис открой ютуб", "шеф сделай потише", "чай поставь таймер", "жаль выключи звук", "дверь закрой окно", "женя сделай погромче", "саша открой ютуб",
])
def test_talk_with_people_is_not_for_us(a, text):
    assert not a.addressed(text)[0]


NOW = datetime(2026, 12, 23, 17, 0)  # среда


@pytest.mark.parametrize("text, want", [
    ("в 8", "23 20:00"), ("завтра в 9 утра", "24 09:00"), ("в 7 вечера", "23 19:00"), ("в 19:45", "23 19:45"), ("в 7 0 5", "23 19:05"),
    ("в пятницу в 6 вечера", "25 18:00"), ("завтра", "24 09:00"), ("в полночь", "24 00:00"), ("послезавтра утром", "25 09:00"),
])
def test_time(text, want):
    assert parse_time(text.split(), NOW).strftime("%d %H:%M") == want


def test_alarm_is_for_the_morning():
    assert parse_time(["в", "7", "30"], NOW, exact=True) == datetime(2026, 12, 24, 7, 30)
