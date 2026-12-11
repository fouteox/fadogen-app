<?php

// Fadogen starts Laravel Octane's FrankenPHP server through this script where
// PHP has no pcntl extension, which is the case of every PHP for Windows.
// Octane's start commands subscribe to SIGINT, SIGTERM and SIGHUP, constants
// that only pcntl defines, so Symfony's console stops on them before either
// command runs. The script registers both commands again without signals,
// then runs the command line it was given in the application of the current
// directory, the way `php artisan` would.

$base = getcwd();

require $base.'/vendor/autoload.php';

$app = require $base.'/bootstrap/app.php';

$kernel = $app->make(Illuminate\Contracts\Console\Kernel::class);

// The providers register Octane's own commands while the application boots,
// so the replacements come after them and take their names.
$kernel->bootstrap();

$kernel->registerCommand(new class extends Laravel\Octane\Commands\StartCommand
{
    public function getSubscribedSignals(): array
    {
        return [];
    }
});

$kernel->registerCommand(new class extends Laravel\Octane\Commands\StartFrankenPhpCommand
{
    public function getSubscribedSignals(): array
    {
        return [];
    }
});

$status = $kernel->handle(
    $input = new Symfony\Component\Console\Input\ArgvInput,
    new Symfony\Component\Console\Output\ConsoleOutput
);

$kernel->terminate($input, $status);

exit($status);
