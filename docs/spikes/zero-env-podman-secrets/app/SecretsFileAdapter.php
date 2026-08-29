<?php
namespace App;
use Dotenv\Repository\Adapter\AdapterInterface;
use PhpOption\Option;
use PhpOption\Some;
use PhpOption\None;

class SecretsFileAdapter implements AdapterInterface
{
    public function __construct(private string $dir = '/run/secrets') {}
    public static function create(): Option { return Some::create(new self()); }
    public function read(string $name): Option
    {
        $p = $this->dir . '/' . strtolower($name);
        if (!is_readable($p)) { return None::create(); }
        $v = trim((string) file_get_contents($p));
        return $v === '' ? None::create() : Some::create($v);
    }
    public function write(string $name, string $value): bool { return false; }
    public function delete(string $name): bool { return false; }
}
