# Puts a policy for Zuse on this computer. Run it as an administrator.
$ErrorActionPreference = 'Stop'
$key = 'HKLM:\Software\Policies\Zuse'

# Start from nothing, so a rule you remove here is removed from the computer.
if (Test-Path $key) { Remove-Item $key -Recurse }
New-Item $key -Force | Out-Null

New-ItemProperty $key organization -PropertyType String -Value 'Example Corp' | Out-Null
New-ItemProperty $key allowedAgents -PropertyType MultiString -Value 'claude-code', 'codex' | Out-Null
New-ItemProperty $key allowedModels -PropertyType MultiString -Value 'claude-*', 'gpt-*' | Out-Null
New-ItemProperty $key maxAccess -PropertyType String -Value 'auto' | Out-Null

# 0 turns something off. Leave a line out to allow it.
New-ItemProperty $key remoteAccess -PropertyType DWord -Value 0 | Out-Null
New-ItemProperty $key cloudComputers -PropertyType DWord -Value 0 | Out-Null
New-ItemProperty $key sharing -PropertyType DWord -Value 0 | Out-Null
New-ItemProperty $key pluginsAndMcp -PropertyType DWord -Value 0 | Out-Null
New-ItemProperty $key automaticUpdates -PropertyType DWord -Value 0 | Out-Null
New-ItemProperty $key usageData -PropertyType DWord -Value 0 | Out-Null
