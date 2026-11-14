# Стандартный вывод
rtools tree .

# Исключения
rtools tree . -I 'node_modules|target|.git'

# Только исходный код
rtools tree . --include '*.rs,*.py,*.ts'

# Выбор токенизатора
rtools tree . --tokenizer o200k_base

# Приблизительный подсчёт
rtools tree . --tokenizer approx

# Только статистика
rtools tree . --summary

# Максимальная глубина
rtools tree . --depth 3

# JSON для AI-агента
rtools tree . --format json

# CSV
rtools tree . --format csv