# When Windows last started, as ticks: not an ISO date, which ConvertFrom-Json would turn into a DateTime.
[string](Get-CimInstance Win32_OperatingSystem).LastBootUpTime.ToUniversalTime().Ticks
